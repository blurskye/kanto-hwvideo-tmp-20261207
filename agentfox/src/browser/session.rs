use std::collections::BTreeSet;

use super::*;

const CLOSE_CALL_TIMEOUT: Duration = Duration::from_secs(2);
const CLOSE_PREP_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

impl BrowserSessionRegistry {
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn unstarted_for_test(profile_root: PathBuf) -> Self {
        Self {
            browser: PathBuf::from("/unreached/agentfox-engine"),
            adblock_cache: adblock::Cache::for_profiles(&profile_root),
            profile_root,
            sessions: Mutex::new(HashMap::new()),
            creation: Mutex::new(()),
            pending_launches: Arc::default(),
            launches: Mutex::new(Vec::new()),
            launch_deadline: None,
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn with_scripted_session_for_test(
        profile_root: PathBuf,
        session_id: &str,
        script: Arc<ScriptedBidi>,
    ) -> Self {
        let registry = Self::unstarted_for_test(profile_root.clone());
        let (event_browser, event_agent) = std::os::unix::net::UnixStream::pair().unwrap();
        let (command_agent, command_browser) = std::os::unix::net::UnixStream::pair().unwrap();
        let pipe = BidiConnection::new(event_agent, command_agent).unwrap();
        let browser = Arc::new(PersistentBidi::for_test(pipe.clone(), "top"));
        let session = Arc::new(BrowserSession {
            id: session_id.into(),
            adblock_cache: adblock::Cache::for_profiles(&profile_root),
            profile: profile_root,
            account: None,
            network: crate::net::Config::default(),
            launch_options: json!({"headless":true,"engine_transport":"pipe","web_push":false}),
            created_at: Instant::now(),
            debug_context: StdMutex::new(None),
            debug_connection: pipe.clone(),
            browser: Arc::downgrade(&browser),
            events: EventLedger::new(session_id),
            state: Mutex::new(BrowserState {
                browser: Some(browser),
                scripted_bidi: Some(script),
                active_context: "top".into(),
                active_frame: None,
                context_parent: HashMap::new(),
                context_top: HashMap::new(),
                context_frame_index: HashMap::new(),
                labels: HashMap::new(),
                discarded_tabs: BTreeMap::new(),
                pages: HashMap::new(),
                prompts: HashMap::new(),
                network: HashMap::new(),
                network_shaping: HashMap::new(),
                console: HashMap::new(),
                downloads: HashMap::new(),
                entropy: Entropy(1),
            }),
            lifecycle: Arc::new(Semaphore::new(MAX_LIFECYCLE_TASKS)),
            lifecycle_tasks: Mutex::new(LifecycleTasks::default()),
            lifecycle_errors: Mutex::new(VecDeque::new()),
            #[cfg(all(test, target_os = "linux"))]
            _test_pipe_peers: Some((event_browser, command_browser)),
        });
        registry
            .sessions
            .lock()
            .await
            .insert(session_key(LOCAL_SESSION_OWNER, session_id), session);
        registry
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) async fn local_session_for_test(&self, session_id: &str) -> Arc<BrowserSession> {
        self.sessions
            .lock()
            .await
            .get(&session_key(LOCAL_SESSION_OWNER, session_id))
            .cloned()
            .unwrap()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn lifecycle_task_count_for_test(&self, session_id: &str) -> usize {
        let session = self.local_session_for_test(session_id).await;
        let count = session
            .lifecycle_tasks
            .lock()
            .await
            .tasks
            .iter()
            .filter(|task| !task.is_finished())
            .count();
        count
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn test_child_id(&self, session_id: &str) -> Option<u32> {
        let session = self.local_session_for_test(session_id).await;
        session
            .browser
            .upgrade()
            .and_then(|browser| browser.test_child_id())
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn network_recording_for_test(&self, session_id: &str) -> bool {
        let session = self.local_session_for_test(session_id).await;
        let recording = session
            .state
            .lock()
            .await
            .network
            .get("top")
            .is_some_and(|capture| capture.subscription.is_some() && capture.streams);
        recording
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn pipe_failure_for_test(&self, session_id: &str) -> Option<String> {
        let session = self.local_session_for_test(session_id).await;
        session.debug_connection.failure()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn lifecycle_state_for_test(&self, session_id: &str) -> Value {
        let session = self.local_session_for_test(session_id).await;
        let state = session.state.lock().await;
        let download = state.downloads.get("top");
        let network = state.network.get("top");
        let console = state.console.get("top");
        json!({
            "download": download.map(|capture| json!({
                "subscription":capture.subscription,
                "unknownSubscription":capture.unknown_subscription,
                "behavior":capture.behavior,
                "journal":capture.journal,
                "poisoned":capture.poisoned,
            })),
            "network": network.map(|capture| json!({
                "subscription":capture.subscription,
                "unknownSubscription":capture.unknown_subscription,
                "collector":capture.collector,
                "unknownCollector":capture.unknown_collector,
                "streams":capture.streams,
                "journal":capture.journal,
                "poisoned":capture.poisoned,
            })),
            "console": console.map(|capture| json!({
                "subscription":capture.subscription,
                "unknownSubscription":capture.unknown_subscription,
                "worker":capture.worker,
                "journal":capture.journal,
                "poisoned":capture.poisoned,
            })),
        })
    }

    pub fn from_env(profile_root: PathBuf) -> Result<Self, String> {
        let browser = std::env::var_os("AGENTFOX_ENGINE_BROWSER")
            .map(PathBuf::from)
            .ok_or_else(|| {
                "AGENTFOX_ENGINE_BROWSER is required for AGENTFOX_BACKEND=native-bidi-v2"
                    .to_string()
            })?;
        let metadata = fs::metadata(&browser)
            .map_err(|error| format!("inspect AgentFox Engine {}: {error}", browser.display()))?;
        if !metadata.is_file() {
            return Err(format!(
                "AGENTFOX_ENGINE_BROWSER is not a file: {}",
                browser.display()
            ));
        }
        prepare_private_directory(&profile_root)?;
        Ok(Self {
            browser,
            adblock_cache: adblock::Cache::for_profiles(&profile_root),
            profile_root,
            sessions: Mutex::new(HashMap::new()),
            creation: Mutex::new(()),
            pending_launches: Arc::default(),
            launches: Mutex::new(Vec::new()),
            launch_deadline: None,
        })
    }

    /// Keeps the compiled filter lists in `dir`, so they outlive this registry's profiles.
    pub fn with_adblock_cache(mut self, dir: PathBuf) -> Self {
        self.adblock_cache = adblock::Cache::at(dir);
        self
    }

    /// Every browser this registry starts must be up by `deadline`; each wait
    /// on the way is cut to the time left.
    pub(crate) fn with_launch_deadline(mut self, deadline: Instant) -> Self {
        self.launch_deadline = Some(deadline);
        self
    }

    /// Compiles these lists for every ad blocking level instead of the built-in ones.
    pub fn with_adblock_lists(
        self,
        lists: Vec<adblock::FilterSource>,
    ) -> Result<Self, DaemonError> {
        self.adblock_cache.choose(lists)?;
        Ok(self)
    }

    /// Chooses new lists while the browser runs and recompiles what it already loaded.
    /// Returns the names of lists that could not be downloaded.
    pub async fn choose_adblock_lists(
        &self,
        conn: &BidiConnection,
        lists: Vec<adblock::FilterSource>,
    ) -> Result<Vec<String>, DaemonError> {
        if !self.adblock_cache.choose(lists)? {
            return Ok(Vec::new());
        }
        Ok(self.adblock_cache.reload(conn).await)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub async fn execute(
        &self,
        session_id: &str,
        command: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        crate::capabilities::validate_session_id(session_id).map_err(bad_request)?;
        let invocation = crate::capabilities::prepare_native_invocation(command, payload)
            .map_err(bad_request)?;
        self.execute_admitted_for(LOCAL_SESSION_OWNER, session_id, command, invocation)
            .await
    }

    pub(crate) async fn execute_admitted_for(
        &self,
        owner: &str,
        session_id: &str,
        command: &str,
        mut invocation: PreparedNativeInvocation,
    ) -> Result<Value, DaemonError> {
        crate::capabilities::validate_session_id(session_id).map_err(bad_request)?;
        scope_remote_invocation(&self.profile_root, owner, command, &mut invocation)?;
        if invocation.route == NativeRoute::Identity {
            return self
                .identities_for(
                    owner,
                    invocation.payload["filter"].as_str().unwrap_or("all"),
                )
                .await;
        }
        if invocation.route == NativeRoute::SessionLifecycle {
            return match invocation.payload["action"].as_str().unwrap_or("list") {
                "list" => self.list_sessions_for(owner).await,
                "info" => Ok(
                    json!({"success":true,"session":self.get_session(owner, session_id).await?.info().await}),
                ),
                "close" => self.close_session_for(owner, session_id).await,
                "net-check" => self.get_session(owner, session_id).await?.net_check().await,
                "open" => {
                    let session = self
                        .ensure_session(owner, session_id, &invocation.payload)
                        .await?;
                    Ok(
                        json!({"success":true,"session":session.info().await,"identity":session.identity()}),
                    )
                }
                _ => Err(bad_request("unknown session action")),
            };
        }
        let session = if invocation.route == NativeRoute::Session
            || (invocation.route == NativeRoute::PackedCapture
                && invocation
                    .payload
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some())
        {
            self.ensure_session(owner, session_id, &invocation.payload)
                .await?
        } else {
            self.get_session(owner, session_id).await?
        };
        if invocation.route == NativeRoute::PackedCapture
            || command_must_complete(command, &invocation.payload)
        {
            return session
                .execute_must_complete(command, invocation.route, invocation.payload)
                .await;
        }
        let mut result = session
            .execute(command, invocation.route, &invocation.payload)
            .await?;
        if invocation.route == NativeRoute::Session
            || invocation.route == NativeRoute::PackedCapture
        {
            result["identity"] = session.identity();
        }
        Ok(result)
    }

    fn check_session_identity(
        &self,
        owner: &str,
        session: &BrowserSession,
        payload: &Value,
    ) -> Result<(), DaemonError> {
        let Some(options) = payload.get("launch_options").and_then(Value::as_object) else {
            return Ok(());
        };
        if options.contains_key("account") || options.contains_key("user_data_dir") {
            let requested = profile_for_payload(&self.profile_root, owner, &session.id, payload)?;
            let requested = crate::bidi::secure_profile_path(&requested).map_err(bad_request)?;
            if requested != session.profile {
                return Err(conflict("session is already running with a different account/profile; close it first or use a different --session")
                    .with_details(json!({"identity":session.identity()})));
            }
        }
        let launch_options = &payload["launch_options"];
        let local = owner == LOCAL_SESSION_OWNER;
        let requested = if launch_options["use_account_network"] == true {
            crate::net::Config::resolve(
                session.account.as_ref().map(|_| session.profile.as_path()),
                launch_options,
                local,
            )
        } else {
            session.network.overridden(launch_options, local)
        }
        .map_err(bad_request)?;
        if requested != session.network {
            return Err(conflict("session is already running with different network settings; close it before changing launch options"));
        }
        if payload["launch_options"]["persist_network"] == true {
            return Err(conflict(
                "close the running session before persisting account network settings",
            ));
        }
        for (name, value) in options {
            if !matches!(name.as_str(), "account" | "user_data_dir")
                && !crate::net::OPTIONS.contains(&name.as_str())
                && session.launch_options.get(name) != Some(value)
            {
                return Err(conflict(format!("session is already running with a different {name}; close it before changing launch options")));
            }
        }
        Ok(())
    }

    async fn ensure_session(
        &self,
        owner: &str,
        session_id: &str,
        payload: &Value,
    ) -> Result<Arc<BrowserSession>, DaemonError> {
        crate::capabilities::validate_session_id(session_id).map_err(bad_request)?;
        let key = session_key(owner, session_id);
        let (creation, profile) = loop {
            if let Some(session) = self.sessions.lock().await.get(&key).cloned() {
                self.check_session_identity(owner, &session, payload)?;
                return Ok(session);
            }

            // Serialize admission and publication, not namespace setup or VPN handshakes.
            let creation = self.creation.lock().await;
            let sessions = self.sessions.lock().await;
            if let Some(session) = sessions.get(&key).cloned() {
                self.check_session_identity(owner, &session, payload)?;
                return Ok(session);
            }
            let profile = profile_for_payload(&self.profile_root, owner, session_id, payload)?;
            let profile = crate::bidi::secure_profile_path(&profile).map_err(bad_request)?;
            let starting = self
                .pending_launches
                .lock()
                .expect("launch reservations")
                .get(&key)
                .map(|launch| launch.done.subscribe());
            if let Some(mut done) = starting {
                // Same session already launching: wait for it to publish or fail
                // (its reservation drops either way), then re-run admission.
                drop(sessions);
                drop(creation);
                let _ = done.changed().await;
                continue;
            }
            let pending = self.pending_launches.lock().expect("launch reservations");
            if sessions.len() + pending.len() >= MAX_SESSIONS {
                return Err(conflict("too many browser sessions (maximum 32)"));
            }
            if sessions
                .keys()
                .chain(pending.keys())
                .filter(|(value, _)| value == owner)
                .count()
                >= MAX_SESSIONS_PER_OWNER
            {
                return Err(conflict(
                    "too many browser sessions for this user (maximum 8)",
                ));
            }
            if sessions.values().any(|session| session.profile == profile)
                || pending.values().any(|launch| launch.profile == profile)
            {
                return Err(conflict(
                    "profile in use by another session; select that session or close it first",
                ));
            }
            drop(pending);
            drop(sessions);
            break (creation, profile);
        };
        let account = identity::account_for_profile(&self.profile_root, owner, &profile);
        let render_mode = RenderMode::from_launch_options(payload).map_err(browser_launch_error)?;
        let transport =
            EngineTransport::from_launch_options(payload).map_err(browser_launch_error)?;
        let web_push = crate::bidi::web_push_enabled(payload).map_err(browser_launch_error)?;
        let adblock_level: Option<adblock::Level> = payload
            .pointer("/launch_options/adblock")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map_err(|_| bad_request("invalid launch_options.adblock level"))?;
        let adblock_cache = self.adblock_cache.clone();
        let options = &payload["launch_options"];
        let persist_network = options["persist_network"] == true;
        if persist_network && account.is_none() {
            return Err(bad_request("persist_network requires a named account"));
        }
        let network = crate::net::Config::resolve(
            account.as_ref().map(|_| profile.as_path()),
            options,
            owner == LOCAL_SESSION_OWNER,
        )
        .map_err(bad_request)?;
        if network.protected() && transport != EngineTransport::Pipe {
            return Err(bad_request(
                "proxy and VPN sessions require the inherited BiDi pipe",
            ));
        }
        let mut launch_options = json!({
            "headless": match render_mode { RenderMode::NativeHeadless => json!(true), RenderMode::Headed => json!(false), RenderMode::Capsule => json!("virtual") },
            "engine_transport": transport.as_str(), "web_push": web_push,
        });
        if let EngineTransport::WebSocket { port } = transport {
            launch_options["bidi_port"] = json!(port);
        }
        launch_options
            .as_object_mut()
            .expect("launch options object")
            .extend(
                network
                    .redacted()
                    .as_object()
                    .expect("redacted network object")
                    .clone(),
            );
        let browser_path = self.browser.clone();
        let profile_path = profile.clone();
        let launch_network = network.clone();
        let launch_deadline = self.launch_deadline;
        self.pending_launches
            .lock()
            .expect("launch reservations")
            .insert(
                key.clone(),
                PendingLaunch {
                    profile: profile.clone(),
                    cancelled: false,
                    done: tokio::sync::watch::channel(()).0,
                },
            );
        let reservation = Arc::new(LaunchReservation {
            pending: Arc::clone(&self.pending_launches),
            key: key.clone(),
        });
        let in_flight = Arc::clone(&reservation);
        let (sender, receiver) = oneshot::channel();
        // Hold the join-handle list until the launch is registered, so daemon
        // shutdown can neither miss the task nor hold admission during startup.
        let mut launches = self.launches.lock().await;
        drop(creation);
        let launch = tokio::spawn(async move {
            let _reservation = in_flight;
            let result = PersistentBidi::open(
                &browser_path,
                &profile_path,
                render_mode,
                transport,
                web_push,
                &launch_network,
                launch_deadline,
            )
            .await;
            if let Err(Ok(browser)) = sender.send(result) {
                let _ = browser.close().await;
            }
        });
        launches.push(launch);
        drop(launches);
        let browser = receiver
            .await
            .map_err(|_| internal("native browser launch task ended without a result"))?
            .map_err(launch_failure)?;
        self.launches
            .lock()
            .await
            .retain(|task| !task.is_finished());
        let debug_connection = browser.control_connection().map_err(browser_error)?;
        let initialize_shields = async {
            let mut settings = if account.is_some() {
                adblock::AccountShields::read(&profile)?
            } else {
                adblock::AccountShields::default()
            };
            if account.is_some() {
                if let Some(level) = adblock_level {
                    settings.level = level;
                }
            }
            adblock::Cache::initialize(
                &debug_connection,
                &settings,
                adblock_level.filter(|_| account.is_none()),
            )
            .await?;
            if account.is_some() && adblock_level.is_some() {
                settings.write(&profile)?;
            }
            launch_options["adblock"] = json!(adblock_level.unwrap_or(settings.level));
            Ok::<_, DaemonError>(())
        };
        if let Err(error) = initialize_shields.await {
            let _ = browser.close().await;
            return Err(error);
        }
        if let Err(error) = browser
            .call("agentfox:browser.notificationEventsStart", json!({}))
            .await
        {
            let _ = browser.close().await;
            return Err(browser_error(error));
        }
        if let Err(error) = browser
            .call(
                "session.subscribe",
                json!({"events": [
                    "browsingContext.userPromptOpened",
                    "browsingContext.userPromptClosed",
                    "browsingContext.navigationStarted",
                    "browsingContext.navigationCommitted",
                    "browsingContext.load",
                    "browsingContext.contextDestroyed",
                    "agentfox:browser.notification",
                    "agentfox:adblock.listsNeeded",
                    "network.responseCompleted",
                    "script.message"
                ]}),
            )
            .await
        {
            let _ = browser.close().await;
            return Err(browser_error(error));
        }
        let active_context = browser.initial_context().to_string();
        let events = EventLedger::new(session_id);
        let mut event_receiver = debug_connection.subscribe_events();
        let event_sink = events.clone();
        let cache = adblock_cache.clone();
        // Keep the companion command connection only while this browser lives.
        let list_connection = debug_connection.clone();
        tokio::spawn(async move {
            loop {
                match event_receiver.recv().await {
                    Ok(packet) => {
                        if packet["method"] == "agentfox:adblock.listsNeeded" {
                            let cache = cache.clone();
                            let conn = list_connection.clone();
                            let tier = packet["params"]["tier"].clone();
                            tokio::spawn(
                                async move { cache.handle_list_request(&conn, &tier).await },
                            );
                        }
                        if let Some(event) = crate::events::normalize_bidi_event(&packet) {
                            event_sink.emit(event);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(lost)) => {
                        event_sink.gap("browser-event-channel", lost);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        event_sink.disconnect("browser connection closed");
                        break;
                    }
                }
            }
        });
        if let Err(error) = browser
            .call("agentfox:adblock.watchListRequests", json!({}))
            .await
        {
            let _ = browser.close().await;
            return Err(browser_error(error));
        }
        let channel = json!({"type":"channel","value":{"channel":crate::events::DOM_CHANNEL}});
        if browser
            .call(
                "script.addPreloadScript",
                json!({
                    "functionDeclaration": DOM_MUTATION_SCRIPT,
                    "arguments": [channel.clone()],
                    "sandbox": INTERNAL_SANDBOX,
                }),
            )
            .await
            .is_err()
        {
            events.gap("dom-preload-installation", 1);
        }
        if browser
            .call(
                "script.callFunction",
                json!({
                    "functionDeclaration":DOM_MUTATION_SCRIPT,
                    "awaitPromise":false,
                    "target":internal_target(&active_context),
                    "arguments":[channel]
                }),
            )
            .await
            .is_err()
        {
            events.gap("dom-current-context-installation", 1);
        }
        if persist_network {
            if let Err(error) = network.save(&profile) {
                let _ = browser.close().await;
                return Err(internal(error));
            }
        }
        let browser = Arc::new(browser);
        let session = Arc::new(BrowserSession {
            id: session_id.to_string(),
            profile,
            account,
            network,
            launch_options,
            adblock_cache,
            created_at: Instant::now(),
            debug_context: StdMutex::new(None),
            debug_connection,
            browser: Arc::downgrade(&browser),
            events,
            lifecycle: Arc::new(Semaphore::new(MAX_LIFECYCLE_TASKS)),
            lifecycle_tasks: Mutex::new(LifecycleTasks::default()),
            lifecycle_errors: Mutex::new(VecDeque::new()),
            #[cfg(all(test, target_os = "linux"))]
            _test_pipe_peers: None,
            state: Mutex::new(BrowserState {
                browser: Some(browser),
                #[cfg(all(test, target_os = "linux"))]
                scripted_bidi: None,
                active_context,
                active_frame: None,
                context_parent: HashMap::new(),
                context_top: HashMap::new(),
                context_frame_index: HashMap::new(),
                labels: HashMap::new(),
                discarded_tabs: BTreeMap::new(),
                pages: HashMap::new(),
                prompts: HashMap::new(),
                network: HashMap::new(),
                network_shaping: HashMap::new(),
                console: HashMap::new(),
                downloads: HashMap::new(),
                entropy: Entropy::new(),
            }),
        });
        if owner == LOCAL_SESSION_OWNER
            && payload.pointer("/launch_options/user_data_dir").is_some()
        {
            if let Err(error) = self.record_profile(&session) {
                // Recording metadata must not leave an untracked live browser on failure.
                let _ = session.close().await;
                return Err(internal(error));
            }
        }
        let creation = self.creation.lock().await;
        let cancelled = self
            .pending_launches
            .lock()
            .expect("launch reservations")
            .get(&key)
            .is_some_and(|launch| launch.cancelled);
        if cancelled {
            drop(creation);
            let _ = session.close().await;
            return Err(conflict("browser launch was cancelled by session shutdown"));
        }
        self.sessions.lock().await.insert(key, session.clone());
        drop(reservation);
        Ok(session)
    }

    async fn get_session(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Arc<BrowserSession>, DaemonError> {
        crate::capabilities::validate_session_id(session_id).map_err(bad_request)?;
        self.sessions
            .lock()
            .await
            .get(&session_key(owner, session_id))
            .cloned()
            .ok_or_else(|| {
                not_found(format!(
                    "Session {session_id:?} does not exist. Run `agentfox --session {session_id} open` first."
                ))
            })
    }

    /// The live BiDi connection of a running session, for an embedding host.
    pub(crate) async fn connection_for(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<BidiConnection, DaemonError> {
        Ok(self
            .get_session(owner, session_id)
            .await?
            .debug_connection
            .clone())
    }

    /// How long the profile and the engine took when this session's browser started.
    pub(crate) async fn launch_steps(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<LaunchSteps, DaemonError> {
        self.get_session(owner, session_id)
            .await?
            .browser
            .upgrade()
            .map(|browser| browser.steps())
            .ok_or_else(|| internal("native BiDi session is closed"))
    }

    pub(crate) async fn event_ledger_for(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Arc<EventLedger>, DaemonError> {
        Ok(self.get_session(owner, session_id).await?.events.clone())
    }

    pub async fn close_session(&self, session_id: &str) -> Result<Value, DaemonError> {
        self.close_session_for(LOCAL_SESSION_OWNER, session_id)
            .await
    }

    pub(crate) async fn close_session_for(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Result<Value, DaemonError> {
        crate::capabilities::validate_session_id(session_id).map_err(bad_request)?;
        let session = self
            .sessions
            .lock()
            .await
            .remove(&session_key(owner, session_id));
        let Some(session) = session else {
            return Err(not_found(format!("Session {session_id:?} does not exist")));
        };
        let identity = session.identity();
        tokio::spawn(async move { session.close().await })
            .await
            .map_err(|error| internal(format!("session cleanup failed: {error}")))??;
        Ok(
            json!({"success": true, "message": format!("Closed {session_id}"), "identity": identity, "profileRetained": true}),
        )
    }

    pub(crate) async fn close_all_for(&self, owner: &str) -> Result<Value, DaemonError> {
        let _creation = self.creation.lock().await;
        self.cancel_pending(Some(owner));
        let keys: Vec<_> = self
            .sessions
            .lock()
            .await
            .keys()
            .filter(|(value, _)| value == owner)
            .cloned()
            .collect();
        let mut sessions = Vec::with_capacity(keys.len());
        let mut registry = self.sessions.lock().await;
        for key in keys {
            if let Some(session) = registry.remove(&key) {
                sessions.push(session);
            }
        }
        drop(registry);
        let mut first_error = None;
        for session in sessions {
            if let Err(error) = session.close().await {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(json!({"success": true, "message": "Closed all user sessions"}))
    }

    fn cancel_pending(&self, owner: Option<&str>) {
        for ((tenant, _), launch) in self
            .pending_launches
            .lock()
            .expect("launch reservations")
            .iter_mut()
        {
            if owner.is_none_or(|owner| tenant == owner) {
                launch.cancelled = true;
            }
        }
    }

    pub async fn close_all(&self) -> Result<Value, DaemonError> {
        let _creation = self.creation.lock().await;
        self.cancel_pending(None);
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .await
            .drain()
            .map(|(_, value)| value)
            .collect();
        let mut first_error = None;
        for session in sessions {
            if let Err(error) = session.close().await {
                first_error.get_or_insert(error);
            }
        }
        for launch in self.launches.lock().await.drain(..) {
            if launch.await.is_err() {
                first_error.get_or_insert_with(|| internal("native browser launch task panicked"));
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(json!({"success": true, "message": "Closed all sessions"}))
    }

    pub async fn list_sessions(&self) -> Result<Value, DaemonError> {
        self.list_sessions_for(LOCAL_SESSION_OWNER).await
    }

    pub(crate) async fn list_sessions_for(&self, owner: &str) -> Result<Value, DaemonError> {
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .await
            .iter()
            .filter(|((value, _), _)| value == owner)
            .map(|(_, session)| session.clone())
            .collect();
        let mut values = Vec::with_capacity(sessions.len());
        for session in sessions {
            values.push(session.info().await);
        }
        Ok(json!({"success": true, "sessions": values}))
    }
}

impl BrowserSession {
    async fn execute_must_complete(
        self: &Arc<Self>,
        command: &str,
        route: NativeRoute,
        payload: Value,
    ) -> Result<Value, DaemonError> {
        let permit = self
            .lifecycle
            .clone()
            .try_acquire_owned()
            .map_err(|_| conflict("too many lifecycle operations (maximum 64)"))?;
        let (mut sender, receiver) = oneshot::channel();
        let session = self.clone();
        let command = command.to_string();
        let mut lifecycle = self.lifecycle_tasks.lock().await;
        if lifecycle.closing {
            return Err(conflict("native session is closing"));
        }
        let mut finished = Vec::new();
        for index in (0..lifecycle.tasks.len()).rev() {
            if lifecycle.tasks[index].is_finished() {
                finished.push(lifecycle.tasks.swap_remove(index));
            }
        }
        lifecycle.tasks.push(tokio::spawn(async move {
            let result = if route == NativeRoute::PackedCapture {
                session.execute_capture(&payload, sender.closed()).await
            } else {
                session.execute(&command, route, &payload).await
            };
            if let Err(Err(error)) = sender.send(result) {
                if error.code == "cancelled" {
                    return;
                }
                session
                    .record_lifecycle_error(format!("{command}: {}", error.message))
                    .await;
            }
            drop(permit);
        }));
        drop(lifecycle);
        for task in finished {
            if task.await.is_err() {
                self.record_lifecycle_error("native lifecycle task panicked".into())
                    .await;
            }
        }
        receiver
            .await
            .map_err(|_| internal("native lifecycle task ended without a result"))?
    }

    async fn record_lifecycle_error(&self, error: String) {
        let mut errors = self.lifecycle_errors.lock().await;
        if errors.len() == MAX_LIFECYCLE_TASKS {
            errors.pop_front();
        }
        errors.push_back(error);
    }

    async fn drain_lifecycle(&self, deadline: tokio::time::Instant) -> Result<(), DaemonError> {
        let tasks = {
            let mut lifecycle = self.lifecycle_tasks.lock().await;
            lifecycle.closing = true;
            std::mem::take(&mut lifecycle.tasks)
        };
        let mut errors = Vec::new();
        let mut tasks = tasks.into_iter();
        while let Some(mut task) = tasks.next() {
            match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => errors.push("native lifecycle task panicked".to_string()),
                Err(_) => {
                    task.abort();
                    for task in tasks {
                        task.abort();
                    }
                    eprintln!("agentfox: session {:?}: lifecycle drain timed out", self.id);
                    errors.push("lifecycle drain timed out".to_string());
                    break;
                }
            }
        }
        errors.extend(self.lifecycle_errors.lock().await.drain(..));
        match errors.is_empty() {
            true => Ok(()),
            false => Err(internal(format!(
                "detached lifecycle task failed: {}",
                errors.join("; ")
            ))),
        }
    }

    fn identity(&self) -> Value {
        json!({"session":self.id,"account":self.account,"profile":self.profile,"persistent":true})
    }

    async fn info(&self) -> Value {
        let state = self.state.lock().await;
        let diagnostics = state
            .browser
            .as_deref()
            .map(PersistentBidi::diagnostics)
            .unwrap_or_else(|| json!({"closed": true}));
        json!({
            "id": self.id,
            "age_seconds": self.created_at.elapsed().as_secs_f64(),
            "backend": "native-bidi-v2",
            "profile": self.profile,
            "account": self.account,
            "persistent": true,
            "launch_options": self.launch_options,
            "network": diagnostics["network"],
            "diagnostics": diagnostics,
        })
    }

    async fn net_check(&self) -> Result<Value, DaemonError> {
        let result = crate::net::run_check(&self.debug_connection)
            .await
            .map_err(browser_error)?;
        let state = self.state.lock().await;
        let browser = state
            .browser
            .as_ref()
            .ok_or_else(|| not_found("session browser is closed"))?;
        browser.record_network_check(result);
        Ok(json!({"success":true,"network":browser.diagnostics()["network"]}))
    }

    async fn close_step<T>(
        &self,
        deadline: tokio::time::Instant,
        operation: &str,
        context: Option<&str>,
        work: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let now = tokio::time::Instant::now();
        if now < deadline {
            match tokio::time::timeout_at(deadline.min(now + CLOSE_CALL_TIMEOUT), work).await {
                Ok(result) => return Some(result),
                Err(_) => eprintln!(
                    "agentfox: session {:?}: {operation} timed out (context: {context:?})",
                    self.id
                ),
            }
        }
        None
    }

    async fn prepare_close(&self, browser: &PersistentBidi, deadline: tokio::time::Instant) {
        let debug_context = self
            .debug_context
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(context) = debug_context {
            self.close_step(
                deadline,
                "stop forensic debug",
                Some(&context),
                debug_command_on_connection(
                    &self.debug_connection,
                    &context,
                    &json!({"action":"stop"}),
                ),
            )
            .await;
        }
        let Some(mut state) = self
            .close_step(deadline, "lock browser state", None, self.state.lock())
            .await
        else {
            return;
        };
        self.close_step(
            deadline,
            "refresh_prompts",
            None,
            state.refresh_prompts(Duration::ZERO),
        )
        .await;
        let prompts: BTreeSet<_> = state.prompts.keys().cloned().collect();
        let mut contexts: BTreeSet<_> = state.pages.keys().cloned().collect();
        contexts.insert(state.active_context.clone());
        contexts.extend(prompts.iter().cloned());
        drop(state);
        for context in &prompts {
            self.close_step(
                deadline,
                "browsingContext.handleUserPrompt",
                Some(context),
                browser.call(
                    "browsingContext.handleUserPrompt",
                    json!({"context": context, "accept": false}),
                ),
            )
            .await;
        }
        for context in &contexts {
            self.close_step(
                deadline,
                "input.releaseActions",
                Some(context),
                browser.call("input.releaseActions", json!({"context": context})),
            )
            .await;
        }
    }

    async fn close(&self) -> Result<(), DaemonError> {
        // Lifecycle draining and prompt/input cleanup get separate budgets so a
        // wedged lifecycle task cannot starve prompt dismissal and input release.
        let lifecycle_result = self
            .drain_lifecycle(tokio::time::Instant::now() + CLOSE_DRAIN_TIMEOUT)
            .await;
        let deadline = tokio::time::Instant::now() + CLOSE_PREP_TIMEOUT;
        let close_result = if let Some(browser) = self.browser.upgrade() {
            self.prepare_close(&browser, deadline).await;
            if tokio::time::Instant::now() >= deadline {
                eprintln!(
                    "agentfox: session {:?}: close preparation budget exhausted",
                    self.id
                );
            }
            browser.close().await.map_err(browser_error)
        } else {
            eprintln!(
                "agentfox: session {:?}: browser handle already released before close",
                self.id
            );
            Ok(())
        };
        self.events.disconnect(if close_result.is_ok() {
            "session closed"
        } else {
            "browser close failed"
        });
        match (lifecycle_result, close_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(lifecycle), Err(close)) => Err(internal(format!(
                "{}; browser close failed: {}",
                lifecycle.message, close.message
            ))),
        }
    }

    async fn execute_capture(
        &self,
        payload: &Value,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<Value, DaemonError> {
        let mut state = self.state.lock().await;
        state.refresh_active().await?;
        if let Some(url) = payload.get("url").and_then(Value::as_str) {
            state.navigate(&json!({"url":url})).await?;
        }
        let mut result =
            crate::scroll::website_scroll_snapshot_with(&mut *state, payload, cancelled).await?;
        result["identity"] = self.identity();
        Ok(result)
    }

    async fn execute(
        &self,
        command: &str,
        route: NativeRoute,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let debug_action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        if command == "debug" {
            let context = self
                .debug_context
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            if let Some(context) = context {
                let result =
                    debug_command_on_connection(&self.debug_connection, &context, payload).await;
                if debug_action == "stop" {
                    self.debug_context
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .take();
                }
                return result;
            }
        }
        if matches!(
            command,
            "open"
                | "goto"
                | "navigate"
                | "back"
                | "forward"
                | "reload"
                | "tab-new"
                | "tab-switch"
                | "tab-close"
                | "frame"
        ) || (command == "tab-resource" && payload["action"] == "restore")
        {
            let context = self
                .debug_context
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            if let Some(context) = context {
                let _ = debug_command_on_connection(
                    &self.debug_connection,
                    &context,
                    &json!({"action":"stop"}),
                )
                .await;
            }
        }
        let mut state = self.state.lock().await;
        if route == NativeRoute::Dialog {
            return state.dialog(payload).await;
        }
        if route == NativeRoute::TabResource && payload["action"] == "list-discarded" {
            return state.tab_resource(payload).await;
        }
        state.refresh_active().await?;
        if route == NativeRoute::Network && payload["action"] == "adblock" {
            let context = payload["context"].as_str().unwrap_or(&state.active_context);
            return self.adblock(context, &payload["shield"]).await;
        }
        let debug_context = (command == "debug").then(|| state.scope_context().to_string());
        let plan = crate::capabilities::native_dispatch_plan(command, route)
            .ok_or_else(|| internal("admitted command has no native dispatch plan"))?;
        let result = match plan {
            NativeDispatchPlan::Route(NativeRoute::Session) => state.open(payload).await,
            NativeDispatchPlan::Route(NativeRoute::SessionLifecycle | NativeRoute::Identity) => {
                unreachable!("registry-level operation")
            }
            NativeDispatchPlan::Navigation(command) => state.navigation(command).await,
            NativeDispatchPlan::Route(NativeRoute::Snapshot) => state.snapshot(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Read) => state.read().await,
            NativeDispatchPlan::Route(NativeRoute::Get) => state.get(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Evaluate) => {
                state.evaluate_command(payload).await
            }
            NativeDispatchPlan::Element(command) => state.element_action(command, payload).await,
            NativeDispatchPlan::Keyboard(command) => state.keyboard_command(command, payload).await,
            NativeDispatchPlan::Route(NativeRoute::Drag) => state.drag(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Scroll) => state.scroll(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Mouse) => state.mouse(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Wait) => state.wait(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Find) => state.find(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Screenshot) => state.screenshot(payload).await,
            NativeDispatchPlan::Route(NativeRoute::PackedCapture) => {
                unreachable!("capture cleanup is session-owned")
            }
            NativeDispatchPlan::Route(NativeRoute::Pdf) => state.pdf(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Set) => state.set_option(payload).await,
            NativeDispatchPlan::Tab("tab-list") => state.list_tabs().await,
            NativeDispatchPlan::Tab("tab-new") => state.new_tab(payload).await,
            NativeDispatchPlan::Tab("tab-switch") => state.switch_tab(payload).await,
            NativeDispatchPlan::Tab("tab-close") => state.close_tab(payload).await,
            NativeDispatchPlan::Tab(_) => unreachable!("closed tab plan"),
            NativeDispatchPlan::Route(NativeRoute::TabResource) => {
                state.tab_resource(payload).await
            }
            NativeDispatchPlan::Route(NativeRoute::Events) => {
                unreachable!("daemon event ledger route")
            }
            NativeDispatchPlan::Route(NativeRoute::Frame) => state.set_frame(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Dialog) => {
                unreachable!("dialog route handled before active refresh")
            }
            NativeDispatchPlan::Route(NativeRoute::Cookies) => state.cookies(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Storage) => state.storage(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Network) => state.network_command(payload).await,
            NativeDispatchPlan::Console(command) => state.console_command(command, payload).await,
            NativeDispatchPlan::Download(_) => state.download_command(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Clipboard) => {
                state.clipboard_command(payload).await
            }
            NativeDispatchPlan::Route(NativeRoute::Permissions) => {
                state.permissions_command(payload).await
            }
            NativeDispatchPlan::Route(NativeRoute::BrowsingData) => {
                state.browsing_data_command(payload).await
            }
            NativeDispatchPlan::Route(NativeRoute::Inspect) => state.deep_inspect(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Dom) => state.dom_command(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Runtime) => state.runtime_command(payload).await,
            NativeDispatchPlan::Route(NativeRoute::Debug) => state.debug_command(payload).await,
            NativeDispatchPlan::Route(NativeRoute::DebuggeeStatus) => state.debuggee_status().await,
            NativeDispatchPlan::Route(NativeRoute::RawBidi) => state.raw(payload).await,
            NativeDispatchPlan::Route(
                NativeRoute::Navigation
                | NativeRoute::Element
                | NativeRoute::Keyboard
                | NativeRoute::Tabs
                | NativeRoute::Console
                | NativeRoute::Download,
            ) => unreachable!("grouped routes have specific plans"),
        };
        drop(state);
        if result.is_ok() && command == "debug" && debug_action == "start" {
            *self
                .debug_context
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = debug_context;
        }
        result
    }
}

pub(super) async fn debug_command_on_connection(
    pipe: &BidiConnection,
    context: &str,
    payload: &Value,
) -> Result<Value, DaemonError> {
    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("status");
    let enabled = std::env::var("AGENTFOX_DEBUG_ACCESS")
        .ok()
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "on"));
    if !enabled {
        if action == "status" {
            return Ok(
                json!({"success":true,"enabled":false,"debuggerAttached":false,"reason":"set AGENTFOX_DEBUG_ACCESS=1 to enable explicit forensic debugging"}),
            );
        }
        return Err(unsupported(
            "forensic debugging requires AGENTFOX_DEBUG_ACCESS=1 before the browser starts",
        ));
    }
    ensure_json_limit(payload, 2 * 1024 * 1024, "debug command")?;
    let include_sensitive = payload
        .get("include_sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if matches!(
        action,
        "source"
            | "search"
            | "paused"
            | "scopes"
            | "evaluate"
            | "execute"
            | "set-variable"
            | "watch"
            | "coverage"
            | "heap-snapshot"
            | "heap-census"
            | "heap-dominator"
            | "heap-object"
            | "heap-retaining-paths"
            | "heap-read"
            | "heap-export"
    ) && !include_sensitive
    {
        return Err(bad_request(format!(
            "debug action {action:?} requires include_sensitive=true"
        )));
    }
    if payload
        .get("context")
        .and_then(Value::as_str)
        .is_some_and(|requested| requested != context)
    {
        return Err(bad_request(
            "debug context changed during the forensic session",
        ));
    }
    if action == "execute" {
        // Explicit forensic evaluation uses the page global.
        let expression = required_str(payload, "expression")?;
        if expression.len() > 1024 * 1024 {
            return Err(bad_request("debug execute expression exceeds 1 MiB"));
        }
        let value = pipe
            .call(
                "script.evaluate",
                json!({
                    "target":{"context":context},
                    "expression":expression,
                    "awaitPromise":payload.get("await_promise").and_then(Value::as_bool).unwrap_or(true),
                    "resultOwnership":"none"
                }),
            )
            .await
            .map_err(browser_error)?;
        return Ok(json!({
            "success":true,
            "action":action,
            "context":context,
            "enabled":true,
            "sensitive":true,
            "value":value,
            "trustedInput":false,
            "bounds":{"maxInputBytes":2*1024*1024,"maxExpressionBytes":1024*1024}
        }));
    }
    if action == "heap-export" {
        let heap = required_str(payload, "heap")?;
        let path = PathBuf::from(required_str(payload, "path")?);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(conflict("heap export path already exists"));
        }
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let temporary = parent.join(format!(".agentfox-heap-{}.part", uuid4()));
        struct RemovePartial(Option<PathBuf>);
        impl Drop for RemovePartial {
            fn drop(&mut self) {
                if let Some(path) = self.0.take() {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let mut cleanup = RemovePartial(Some(temporary.clone()));
        let mut file = crate::sys::open_no_follow(
            fs::OpenOptions::new().write(true).create_new(true),
            &temporary,
        )
        .map_err(|error| internal(format!("create heap export: {error}")))?;
        let mut offset = 0u64;
        loop {
            let result = pipe
                .call(
                    "agentfox:debug.run",
                    json!({"action":"heap-read","context":context,"heap":heap,"offset":offset,"maxBytes":4*1024*1024}),
                )
                .await
                .map_err(browser_error)?;
            let encoded = result
                .get("bytes")
                .and_then(Value::as_str)
                .ok_or_else(|| internal("heap-read returned no bytes"))?;
            let bytes = base64::engine::general_purpose::URL_SAFE
                .decode(encoded)
                .map_err(|error| internal(format!("decode heap chunk: {error}")))?;
            file.write_all(&bytes)
                .map_err(|error| internal(format!("write heap export: {error}")))?;
            offset = offset.saturating_add(bytes.len() as u64);
            if offset > 1024 * 1024 * 1024 {
                return Err(bad_request("heap export exceeds the 1 GiB safety bound"));
            }
            if result.get("eof").and_then(Value::as_bool) == Some(true) {
                break;
            }
            if bytes.is_empty() {
                return Err(internal("heap export made no progress"));
            }
        }
        file.sync_all()
            .map_err(|error| internal(format!("sync heap export: {error}")))?;
        drop(file);
        fs::hard_link(&temporary, &path)
            .map_err(|error| internal(format!("publish heap export: {error}")))?;
        fs::remove_file(&temporary)
            .map_err(|error| internal(format!("remove heap export temporary file: {error}")))?;
        cleanup.0 = None;
        return Ok(
            json!({"success":true,"action":action,"heap":heap,"path":path,"bytes":offset,"mode":"0600","sensitive":true,"trustedInput":false}),
        );
    }
    let mut options = payload.clone();
    options["context"] = json!(context);
    options.as_object_mut().unwrap().remove("include_sensitive");
    let value = pipe
        .call("agentfox:debug.run", options)
        .await
        .map_err(browser_error)?;
    ensure_json_limit(&value, MAX_DEEP_INSPECT_BYTES, "debug result")?;
    Ok(json!({
        "success":true,
        "action":action,
        "context":context,
        "enabled":true,
        "sensitive":include_sensitive,
        "value":value,
        "trustedInput":false,
        "bounds":{"maxInputBytes":2*1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES,"maxHeapExportBytes":1024_u64*1024*1024}
    }))
}
