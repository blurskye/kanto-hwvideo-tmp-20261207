//! Owns standalone hosting and the resource-opening, dispatcher and shutdown
//! steps shared with managed hosting.
//! `launch`, `launch_ssr` and `run` start a host; `open_resources` takes installed
//! resources under a lock, and `serve_until` and `stop_owned_work` handle bounded cleanup.
//! It does not implement HTTP authorization or the agent loop; `kanto_api::host`
//! assembles guarded routes and `kanto_runtime::runs` executes agent work.

use anyhow::Context as _;
use dioxus::server::axum;
use futures_util::FutureExt;
use kanto_api::host::Frontend;
use kanto_platform::installation::Directory;
use kanto_runtime::resources::{InstallationLease, RuntimeResources, ShutdownReport};
use std::{future::IntoFuture, net::SocketAddr, path::Path, sync::Arc, time::Duration};

/// Upper bound for stopping owned discovery/execution/provider/effect work
/// while the installation lock is still held.
pub const OWNED_SHUTDOWN_BOUND: Duration = Duration::from_secs(10);

/// Upper bound for draining in-flight HTTP ingress after the owned gate closes.
pub const INGRESS_DRAIN_BOUND: Duration = Duration::from_secs(10);

/// Upper bound for stopping the optional machine ingress during shutdown.
pub const IROH_SHUTDOWN_BOUND: Duration = Duration::from_secs(5);

/// A startup failure whose cleanup already ran. Every failed cleanup step is
/// attached to the original error, which stays the returned error.
pub(crate) fn with_cleanup_failures(
    error: anyhow::Error,
    cleanup: impl IntoIterator<Item = anyhow::Result<()>>,
) -> anyhow::Error {
    cleanup
        .into_iter()
        .fold(error, |error, failure| match failure {
            Ok(()) => error,
            Err(failure) => error.context(format!("Startup cleanup also failed: {failure:#}")),
        })
}

pub(crate) fn finish_cleanup<T>(
    result: anyhow::Result<T>,
    cleanup: impl IntoIterator<Item = anyhow::Result<()>>,
) -> anyhow::Result<T> {
    cleanup
        .into_iter()
        .fold(result, |result, cleanup| match (result, cleanup) {
            (result, Ok(())) => result,
            (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => {
                Err(error.context(format!("Cleanup also failed: {cleanup:#}")))
            }
        })
}

/// Machine ingress shutdown under its bound; an elapsed bound is a failure.
#[cfg(feature = "iroh")]
pub(crate) async fn bounded_machine_shutdown(
    shutdown: impl std::future::Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<()> {
    tokio::time::timeout(IROH_SHUTDOWN_BOUND, shutdown)
        .await
        .map_err(|_| anyhow::anyhow!("Machine ingress shutdown timed out."))?
}

/// Serve the real host router until `shutdown` resolves, then close the owned
/// gate and stop owned work *before* waiting for ingress. HTTP graceful drain
/// waits for response bodies such as live run-event subscriptions, and those
/// subscriptions only end once execution/provider work has stopped; stopping
/// ingress first would deadlock both. The drain and the owned stop are both
/// bounded and run on this same executor, and any error - including a serve
/// error after dispatcher startup - still stops the owned dispatcher before
/// returning, so no caller can leak registered work.
pub async fn serve_until(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    resources: &RuntimeResources,
    dispatcher: OwnedDispatchers,
    shutdown: impl std::future::Future<Output = ()>,
    ingress_bound: Duration,
    owned_bound: Duration,
) -> anyhow::Result<ShutdownReport> {
    serve_installed_until(
        listener,
        app,
        resources,
        dispatcher,
        shutdown,
        ingress_bound,
        owned_bound,
        #[cfg(unix)]
        None,
    )
    .await
}

async fn serve_installed_until(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    resources: &RuntimeResources,
    dispatcher: OwnedDispatchers,
    shutdown: impl std::future::Future<Output = ()>,
    ingress_bound: Duration,
    owned_bound: Duration,
    #[cfg(unix)] languages: Option<&kanto_api::host::LanguageRuntime>,
) -> anyhow::Result<ShutdownReport> {
    let (drain, _) = tokio::sync::watch::channel(false);
    let mut drain_receiver = drain.subscribe();
    let serve = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            while !*drain_receiver.borrow_and_update() {
                if drain_receiver.changed().await.is_err() {
                    break;
                }
            }
        })
        // The graceful wrapper is only an IntoFuture; pin the real serve future
        // so select!/timeout can poll it.
        .into_future();
    tokio::pin!(serve);
    tokio::pin!(shutdown);
    let finished = tokio::select! {
        biased;
        _ = &mut shutdown => None,
        result = &mut serve => Some(result),
    };
    // Signal boundary: close admission and start graceful ingress drain before
    // awaiting any connection, so active subscribers can observe the terminal
    // settlement that owned execution/provider cleanup is about to produce.
    resources.handles.lifecycle.request_stop();
    drain.send_replace(true);
    let owned = async {
        #[cfg(unix)]
        if let Some(languages) = languages {
            let (owned, language) = tokio::join!(
                stop_owned_work(resources, dispatcher, owned_bound),
                languages.shutdown(owned_bound)
            );
            return finish_cleanup(owned, [language]);
        }
        stop_owned_work(resources, dispatcher, owned_bound).await
    };
    let drained = async {
        if let Some(result) = finished {
            return result.map_err(anyhow::Error::from);
        }
        match tokio::time::timeout(ingress_bound, &mut serve).await {
            Ok(result) => result.map_err(anyhow::Error::from),
            Err(_) => Err(anyhow::anyhow!(
                "Standalone HTTP ingress did not drain within {ingress_bound:?}."
            )),
        }
    };
    let (owned, drained) = tokio::join!(owned, drained);
    match (owned, drained) {
        (Ok(report), Ok(())) => Ok(report),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(drain_error)) => Err(error.context(format!(
            "Standalone HTTP ingress also failed to drain: {drain_error:#}"
        ))),
    }
}

/// Bounded stop of everything this runtime owns before daemon composition
/// releases its installation lock. The discovery loop is joined first, then
/// admission closes and execution/effect tasks stop cooperatively; a stop that
/// could not quiesce or join is reported, never silently claimed clean.
pub async fn stop_owned_work(
    resources: &RuntimeResources,
    dispatchers: OwnedDispatchers,
    bound: Duration,
) -> anyhow::Result<ShutdownReport> {
    resources.handles.lifecycle.request_stop();
    let deadline = tokio::time::Instant::now() + bound;
    // Background owners see the same closed admission gate and join together.
    let (
        dispatcher_stopped,
        schedules_stopped,
        embeddings_stopped,
        attention_stopped,
        connectors_stopped,
    ) = tokio::join!(
        dispatchers.tasks.stop(bound),
        dispatchers.schedules.stop(bound),
        dispatchers.embeddings.stop(bound),
        dispatchers.attention.stop(bound),
        async move {
            match dispatchers.connectors {
                None => true,
                Some((owner, runtime)) => {
                    let result = tokio::time::timeout(bound, owner.shutdown()).await;
                    drop(runtime); // keep the installed adapter root through the join
                    matches!(result, Ok(Ok(())))
                }
            }
        },
    );
    let report = resources
        .shutdown_owned_work(deadline.saturating_duration_since(tokio::time::Instant::now()))
        .await;
    let owned = if report.clean() {
        Ok(report)
    } else {
        Err(UncleanOwnedShutdown { report }.into())
    };
    let background = if dispatcher_stopped
        && schedules_stopped
        && embeddings_stopped
        && attention_stopped
        && connectors_stopped
    {
        Ok(())
    } else {
        Err(anyhow::anyhow!("Task, schedule, memory or connector background work did not stop cleanly within the shutdown bound."))
    };
    #[cfg(target_os = "linux")]
    let terminals = if resources.handles.terminals.unsettled_count() == 0 {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "Terminal process cleanup was not confirmed."
        ))
    };
    finish_cleanup(
        owned,
        [
            background,
            #[cfg(target_os = "linux")]
            terminals,
        ],
    )
}

/// A refused daemon-owned stop: the bounded shutdown completed, but its report
/// was not clean. The report is retained so the caller can surface exactly what
/// had to be forced instead of only a formatted string.
#[derive(Debug)]
pub struct UncleanOwnedShutdown {
    pub report: ShutdownReport,
}

impl std::fmt::Display for UncleanOwnedShutdown {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Owned execution or effect work did not stop cleanly: {:?}",
            self.report
        )
    }
}

impl std::error::Error for UncleanOwnedShutdown {}

/// Standalone hosting of the shared graphical app; the caller supplies the
/// component and no browser/platform graph pulls in backend startup.
pub fn launch_ssr(
    app: fn() -> dioxus::prelude::Element,
    setup_output: Option<std::io::Stdout>,
) -> anyhow::Result<()> {
    launch(kanto_api::host::ssr_frontend(app), setup_output)
}

/// Synchronous launcher boundary; the owned executor and canonical resources
/// are created here and nowhere else.
pub fn launch(frontend: Frontend, setup_output: Option<std::io::Stdout>) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let data_dir = kanto_platform::paths::default_data_dir()?;
        run(
            dioxus::cli_config::fullstack_address_or_localhost(),
            &data_dir,
            frontend,
            setup_output,
        )
        .await
    })
}

/// The one exclusive installation authority shared by managed and standalone
/// composition. It owns the secured installation directory and the locked
/// `daemon.lock` gate; the same physical root therefore shares one lock name
/// and one inode across both hosting paths, never competing locks.
pub struct InstallationAuthority {
    directory: Arc<Directory>,
    lease: Arc<InstallationLease>,
}

impl InstallationAuthority {
    /// Opens (creating at mode 0700 when absent) the explicit installation root
    /// and takes its one installation gate. Fails before any bootstrap,
    /// credential or store work when another runtime owns the root.
    pub fn acquire(data_dir: &Path) -> anyhow::Result<Self> {
        Self::acquire_at(Arc::new(Directory::open(data_dir)?))
    }

    /// Takes the gate on a directory the caller already opened for its own
    /// managed lifecycle files.
    pub fn acquire_at(directory: Arc<Directory>) -> anyhow::Result<Self> {
        let file = directory.file("daemon.lock", true)?;
        let lease =
            InstallationLease::try_lock(file).context("Another daemon owns this installation.")?;
        Ok(Self {
            directory,
            lease: Arc::new(lease),
        })
    }

    pub fn directory(&self) -> &Arc<Directory> {
        &self.directory
    }

    /// The lease cloned into the runtime handles and every owned task context.
    pub fn lease(&self) -> Arc<InstallationLease> {
        Arc::clone(&self.lease)
    }
}

/// Opens the authoritative installation root. The lease is held by
/// `authority` and attached to the runtime handles; callers must keep the
/// authority alive until owned work has stopped.
pub async fn open_resources(authority: &InstallationAuthority) -> anyhow::Result<RuntimeResources> {
    let resources =
        RuntimeResources::open_exclusive(&authority.directory.path, authority.lease()).await?;
    kanto_runtime::providers::session::remove_orphan_data(
        &resources.store.database,
        &resources.data_dir,
    )
    .await?;
    kanto_runtime::conversations::calls::recover(&resources.store.database).await?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    kanto_runtime::execution::command::jobs::recover(
        &resources.store.database,
        &resources.data_dir,
    )
    .await?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    kanto_runtime::execution::command::jobs::remove_orphan_logs(
        &resources.store.database,
        &authority.directory.path,
    )
    .await?;
    kanto_runtime::memory::embedding::recover_initializations(&resources.store.database).await?;
    kanto_runtime::memory::embedding::recover_embedding_jobs(&resources.store.database).await?;
    kanto_runtime::providers::operations::media::recover_incomplete(&resources.store.database)
        .await?;
    // Hook invocations interrupted by a crash stay unknown; nothing re-runs them.
    kanto_runtime::hooks::recover(&resources.store.database).await?;
    // Interrupted banked-reset claims are settled from local state only; no provider request is sent.
    kanto_runtime::providers::resets::manual::recover(&resources.store.database).await?;
    kanto_runtime::providers::accounts::service::recover_deleted_account_files(
        &resources.store.database,
        &resources.data_dir,
    )
    .await?;
    kanto_runtime::integrations::mcp::settings::McpSettings::new(
        resources.store.database.clone(),
        resources.credentials.clone(),
        resources.handles.mcp_stdio.clone(),
        resources.data_dir.clone(),
    )
    .reconcile()
    .await?;
    Ok(resources)
}

/// Installation-owned background loops, never mounted in a frontend or request.
pub struct OwnedDispatchers {
    tasks: kanto_runtime::tasks::dispatch::Dispatcher,
    schedules: kanto_runtime::schedules::dispatch::Dispatcher,
    embeddings: kanto_runtime::memory::worker::Worker,
    attention: kanto_runtime::attention::Watcher,
    connectors: Option<(
        kanto_runtime::integrations::communication::daemon::ConnectorOwner,
        Arc<kanto_runtime::integrations::communication::ConnectorRuntime>,
    )>,
}

pub fn task_dispatcher(resources: &RuntimeResources) -> anyhow::Result<OwnedDispatchers> {
    dispatchers(resources, None)
}

fn dispatchers(
    resources: &RuntimeResources,
    connectors: Option<Arc<kanto_runtime::integrations::communication::ConnectorRuntime>>,
) -> anyhow::Result<OwnedDispatchers> {
    let context = resources.run_context();
    anyhow::ensure!(
        !resources.handles.lifecycle.is_stopping(),
        "Runtime is stopping; discovery was not started."
    );
    Ok(OwnedDispatchers {
        tasks: kanto_runtime::tasks::dispatch::Dispatcher::start(&context),
        schedules: kanto_runtime::schedules::dispatch::Dispatcher::start(
            &context,
            context.schedule_admission()?,
        ),
        embeddings: kanto_runtime::memory::worker::Worker::start(&context),
        attention: kanto_runtime::attention::Watcher::start(
            resources,
            kanto_api::attention::outside_source(resources, connectors),
        ),
        connectors: None,
    })
}

/// Start only after fallible ingress composition; failed startup still joins the
/// original discovery/execution owners before releasing installation custody.
pub(crate) async fn start_dispatchers(
    resources: &RuntimeResources,
    connectors: Arc<kanto_runtime::integrations::communication::ConnectorRuntime>,
) -> anyhow::Result<OwnedDispatchers> {
    let mut owned = dispatchers(resources, Some(connectors.clone()))?;
    match kanto_runtime::integrations::communication::daemon::spawn(connectors.as_ref().clone())
        .await
    {
        Ok(owner) => {
            owned.connectors = Some((owner, connectors));
            Ok(owned)
        }
        Err(error) => {
            let cleanup = stop_owned_work(resources, owned, OWNED_SHUTDOWN_BOUND).await;
            Err(with_cleanup_failures(error, [cleanup.map(drop)]))
        }
    }
}

pub async fn run(
    bind: SocketAddr,
    data_dir: &Path,
    frontend: Frontend,
    setup_output: Option<std::io::Stdout>,
) -> anyhow::Result<()> {
    check_setup_output(setup_output.as_ref())?;
    // Effect-free configuration preflight before the installation root or
    // daemon.lock can be created: an unsupported recorded or environment
    // configuration must not leave lifecycle files behind on refusal.
    kanto_runtime::resources::ensure_supported_installation_configuration(data_dir)?;
    // Bind first: an occupied or foreign port fails before any bootstrap or
    // pending database transition. The shared installation authority is taken
    // after that fallible check and before `open_resources` applies a pending
    // transition, so a second host on the same root refuses before any copy.
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let authority = InstallationAuthority::acquire(data_dir)?;
    // From here on, the folder as opened: system links on the way are resolved,
    // and the language runtime checks that resources and security agree on it.
    let opened = authority.directory.path.clone();
    let data_dir = opened.as_path();
    // Recovery can be inside a storage write or filesystem operation that
    // cannot be cancelled safely. Preserve normal process signals until it
    // finishes; install graceful shutdown before any background owners start.
    let resources = open_resources(&authority).await?;
    let signal = shutdown_signal()?;
    tokio::pin!(signal);
    #[cfg(target_os = "linux")]
    let (resources, connectors) = crate::installation::connectors::install(resources).await?;
    if signal.as_mut().now_or_never().is_some() {
        return Ok(());
    }
    let store = &resources.store;
    let address = listener.local_addr()?;
    let development_proxy = if cfg!(debug_assertions) && dioxus::cli_config::is_cli_enabled() {
        dioxus::cli_config::devserver_raw_addr()
    } else {
        None
    };
    let (security, origin) = kanto_api::host::http_security(
        store,
        data_dir,
        address,
        std::env::var("KANTO_PUBLIC_ORIGIN").ok(),
        development_proxy,
    )?;
    #[cfg(target_os = "linux")]
    let security = {
        let mut security = security;
        if let Some(endpoint) = security.policy.engine_endpoint(address) {
            let _ = resources.handles.engine_endpoint.set(endpoint);
        }
        security
    };
    anyhow::ensure!(bind.ip().is_loopback() || origin.starts_with("https://"), "Non-loopback bindings require an HTTPS KANTO_PUBLIC_ORIGIN and protected TLS proxy ingress.");
    if !store.identity().owner_configured().await? {
        store.identity().ensure_initialization_token(data_dir)?;
        eprintln!(
            "First-owner proof is in {}. Enter it in setup; do not share or log it.",
            data_dir.join("initialization-token").display()
        );
    }
    #[cfg(unix)]
    let languages = kanto_api::host::LanguageRuntime::new(&resources, &security)?;
    let app = kanto_api::host::router(frontend, resources.clone(), security);
    #[cfg(target_os = "linux")]
    let app = app.layer(axum::Extension(connectors.as_ref().clone()));
    #[cfg(target_os = "linux")]
    let app = crate::installation::connectors::with_hook_capabilities(app, &resources);
    #[cfg(unix)]
    let app = languages.attach(app);
    #[cfg(feature = "iroh")]
    let iroh =
        kanto_api::iroh_runtime::native::start_server(resources.clone(), app.clone(), &origin)
            .await?;
    #[cfg(feature = "iroh")]
    let app = iroh.with_machine_ingress(app);
    // The in-process bridge is visible only to server-rendering composition, and
    // it captures the machine-aware router so SSR calls see the same routes.
    let app = crate::presentation::attach(app);
    #[cfg(feature = "iroh")]
    eprintln!("Kanto Bot Iroh endpoint: {}", iroh.endpoint_id());
    #[cfg(feature = "iroh")]
    if let Some(output) = setup_output {
        let result = tokio::select! {
            biased;
            _ = &mut signal => return bounded_machine_shutdown(iroh.shutdown()).await,
            result = show_setup_ticket(&iroh, output) => result,
        };
        if let Err(error) = result {
            return Err(with_cleanup_failures(
                error,
                [bounded_machine_shutdown(iroh.shutdown()).await],
            ));
        }
    }
    if signal.as_mut().now_or_never().is_some() {
        #[cfg(feature = "iroh")]
        return bounded_machine_shutdown(iroh.shutdown()).await;
        #[cfg(not(feature = "iroh"))]
        return Ok(());
    }
    // The dispatcher starts only after every fallible ingress/identity step, so
    // a startup failure cannot leak its background discovery loop. Its stop is
    // owned by `serve_until` on every later exit, including serve errors.
    #[cfg(target_os = "linux")]
    let discovery = start_dispatchers(&resources, connectors.clone()).await;
    #[cfg(not(target_os = "linux"))]
    let discovery = task_dispatcher(&resources);
    let tasks = match discovery {
        Ok(tasks) => tasks,
        Err(error) => {
            #[cfg(feature = "iroh")]
            let error =
                with_cleanup_failures(error, [bounded_machine_shutdown(iroh.shutdown()).await]);
            return Err(error);
        }
    };
    #[cfg(unix)]
    if let Err(error) = languages.start() {
        // Task discovery is already owned at this boundary; startup failure
        // must stop it before the installation authority can be released.
        // Every cleanup step runs even when an earlier one fails.
        let error = with_cleanup_failures(
            error,
            [
                stop_owned_work(&resources, tasks, OWNED_SHUTDOWN_BOUND)
                    .await
                    .map(drop),
                languages.shutdown(OWNED_SHUTDOWN_BOUND).await,
            ],
        );
        #[cfg(feature = "iroh")]
        let error = with_cleanup_failures(error, [bounded_machine_shutdown(iroh.shutdown()).await]);
        return Err(error);
    }
    kanto_runtime::providers::accounts::service::start_deleted_account_cleanup(&resources);
    eprintln!("Kanto Bot runtime listening at {origin}");
    let serve = serve_installed_until(
        listener,
        app,
        &resources,
        tasks,
        signal,
        INGRESS_DRAIN_BOUND,
        OWNED_SHUTDOWN_BOUND,
        #[cfg(unix)]
        Some(&languages),
    );
    let (report, ()) = tokio::join!(serve, crate::model_serving::run(&resources));
    // Machine ingress stops after the owned gate/HTTP boundary and before the
    // canonical store is dropped, bounded like the installed daemon path.
    #[cfg(feature = "iroh")]
    let report = finish_cleanup(report, [bounded_machine_shutdown(iroh.shutdown()).await]);
    report.map(drop)
}

pub(crate) fn check_setup_output(output: Option<&std::io::Stdout>) -> anyhow::Result<()> {
    use std::io::IsTerminal;

    if let Some(output) = output {
        anyhow::ensure!(cfg!(feature = "iroh"), "Machine pairing is unavailable.");
        anyhow::ensure!(output.is_terminal(), "Run --setup-ticket in a terminal.");
    }
    Ok(())
}

#[cfg(feature = "iroh")]
async fn show_setup_ticket(
    server: &kanto_api::iroh_runtime::native::RunningIrohServer,
    output: std::io::Stdout,
) -> anyhow::Result<()> {
    let ticket = server
        .create_setup_ticket()
        .await
        .context("Could not create a first-owner pairing ticket.")?;
    // A blocked terminal must not hold up shutdown. Tokio would wait for a
    // spawn_blocking worker when dropping the launcher's runtime.
    let (sent, written) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .spawn(move || {
            if !sent.is_closed() {
                let _ = sent.send(write_setup_ticket(output, &ticket));
            }
        })
        .context("Could not start setup ticket output.")?;
    written
        .await
        .context("Setup ticket output did not finish.")?
}

#[cfg(feature = "iroh")]
pub(crate) fn write_setup_ticket(output: std::io::Stdout, ticket: &str) -> anyhow::Result<()> {
    use std::io::Write;

    let mut output = output.lock();
    writeln!(
        output,
        "Pair the first device with this one-time ticket:\n{ticket}"
    )?;
    if let Some(qr) = kanto_api::iroh_runtime::native::render_ticket_qr(ticket) {
        writeln!(output, "{qr}")?;
    }
    output.flush()?;
    Ok(())
}

/// Register listeners before starting background owners. Once received, the
/// signal is observed at the next startup boundary or by the serving loop.
pub(crate) fn shutdown_signal() -> anyhow::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        Ok(async move {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = interrupt.recv() => {},
            }
        })
    }
    #[cfg(windows)]
    {
        let mut interrupt = tokio::signal::windows::ctrl_c()?;
        let mut close = tokio::signal::windows::ctrl_close()?;
        Ok(async move {
            tokio::select! {
                _ = interrupt.recv() => {},
                _ = close.recv() => {},
            }
        })
    }
}

// The fixtures make owner-only folders the Unix way.
#[cfg(all(test, unix))]
mod tests;
