//! Owns packaged daemon startup, local TCP listeners, the private socket (a Unix
//! socket, or a named pipe on Windows) and managed shutdown.
//! `launch` validates the package and creates the executor; `run` opens installed
//! resources, assembles authenticated routes and starts background owners.
//! It does not implement domain operations or a second resource lifecycle;
//! runtime modules own behavior and `lifecycle` supplies shared startup and cleanup.
#[cfg(feature = "iroh")]
use crate::lifecycle::{bounded_machine_shutdown, check_setup_output, write_setup_ticket};
use crate::lifecycle::{
    finish_cleanup, open_resources, shutdown_signal, start_dispatchers, stop_owned_work,
    with_cleanup_failures, InstallationAuthority, INGRESS_DRAIN_BOUND, OWNED_SHUTDOWN_BOUND,
};
use anyhow::{ensure, Context, Result};
use dioxus::server::axum::{
    self, extract::Extension, http::StatusCode, routing::post, Json, Router,
};
use futures_util::FutureExt;
use kanto_api::{
    auth::http::{HttpPolicy, HttpState},
    host,
};
use kanto_contracts::daemon::{DaemonPrincipal, DaemonReady, API_VERSION, DEFAULT_PORT};
use kanto_platform::installation::{self, Directory};
use kanto_runtime::identity::{caller::AuthenticatedCaller, IdentityService, Principal};
use private_socket::{LocalIngress, PrivateSocket};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;
#[cfg(target_os = "linux")]
pub(crate) mod connectors;
mod local_sign_in;
mod package;
mod private_socket;
#[cfg(all(test, target_os = "linux"))]
mod tests;

#[derive(Clone)]
struct State {
    ready: DaemonReady,
    identity: IdentityService,
    shutdown: watch::Sender<bool>,
}
async fn ready(
    Extension(state): Extension<State>,
    local: Option<Extension<LocalIngress>>,
) -> Result<Json<DaemonReady>, StatusCode> {
    let _local = local.ok_or(StatusCode::NOT_FOUND)?;
    let mut ready = state.ready;
    ready.setup_required = !state
        .identity
        .owner_configured()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(ready))
}
async fn session(Extension(principal): Extension<Principal>) -> Json<DaemonPrincipal> {
    Json(DaemonPrincipal {
        user_id: principal.user_id().into(),
    })
}
async fn shutdown(
    Extension(state): Extension<State>,
    Extension(caller): Extension<AuthenticatedCaller>,
) -> Result<Json<()>, (StatusCode, &'static str)> {
    caller.request_runtime_stop().await.map_err(|error| {
        if error.is::<tokio::time::error::Elapsed>() {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Daemon is busy. Try shutting it down again.",
            )
        } else {
            (StatusCode::FORBIDDEN, "")
        }
    })?;
    state.shutdown.send_replace(true);
    Ok(Json(()))
}
#[cfg(feature = "iroh")]
async fn bootstrap_ticket(
    local: Option<Extension<LocalIngress>>,
    Extension(ingress): Extension<kanto_api::machines::MachineIngress>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let _local = local.ok_or(StatusCode::NOT_FOUND)?;
    let ticket = ingress
        .create_bootstrap_ticket(kanto_platform::clock::unix_timestamp())
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(ticket),
    ))
}

async fn stopped(mut receiver: watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            break;
        }
    }
}

/// Print a first-owner ticket from the running managed daemon to a terminal.
#[cfg(feature = "iroh")]
pub fn show_running_setup_ticket(output: std::io::Stdout) -> Result<()> {
    check_setup_output(Some(&output))?;
    let installation = kanto_client::local::LocalInstallation::default_installation()?;
    let ticket = tokio::runtime::Runtime::new()?
        .block_on(installation.bootstrap_ticket())
        .context("Could not get a first-owner pairing ticket from the running daemon.")?;
    write_setup_ticket(output, &ticket)
}

fn require_production_package() -> Result<()> {
    ensure!(
        !cfg!(debug_assertions),
        "Managed daemon requires a production bundle; use scripts/package-daemon.sh."
    );
    Ok(())
}

/// Write the manifest for a package: the folder this executable is in, or `package`,
/// whose own `kanto-daemon` is hashed. A package this machine cannot run (aarch64
/// packaged on x86_64, or one whose loader the build machine lacks) is written by a
/// daemon of the same revision that runs here.
pub fn write_package_manifest(package: Option<&std::path::Path>) -> Result<()> {
    require_production_package()?;
    let (directory, executable) = match package {
        Some(package) => (
            package.to_owned(),
            package.join(format!("kanto-daemon{}", std::env::consts::EXE_SUFFIX)),
        ),
        None => {
            let executable = std::env::current_exe()?;
            let directory = executable
                .parent()
                .context("Daemon has no package directory.")?
                .to_owned();
            (directory, executable)
        }
    };
    package::write(&directory, &executable)
}

/// Print the browser this package starts and the environment of a session set up in
/// `run`, for package checks.
pub fn print_browser_runtime(run: &std::path::Path) -> Result<()> {
    require_production_package()?;
    let browser = kanto_runtime::browser::sessions::installed_browser(run)?;
    println!("{browser}");
    Ok(())
}

/// Check a complete installer package and print the sizes and hashes to copy.
pub fn check_install_package(data_dir: &std::path::Path) -> Result<()> {
    require_production_package()?;
    installation::check_socket_path(data_dir)?;
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .context("Daemon has no package directory.")?;
    let files = package::install_files(directory, &executable)?;
    let release = &files["kanto-daemon"].sha256[..16];
    println!(
        "{}",
        serde_json::json!({"files": files, "release": release})
    );
    Ok(())
}

/// Called before creating a Tokio executor, so environment-based Dioxus asset
/// configuration is set once before any worker threads or frontend are created.
pub fn launch(app: fn() -> dioxus::prelude::Element) -> Result<()> {
    require_production_package()?;
    let executable = std::env::current_exe()?.canonicalize()?;
    let package_dir = executable
        .parent()
        .context("Daemon executable has no package directory.")?;
    package::verify(package_dir, &executable)?;
    std::env::set_var("DIOXUS_PUBLIC_PATH", package_dir.join("public"));
    let data_dir = kanto_platform::paths::default_data_dir()?;
    installation::check_socket_path(&data_dir)?;
    // Effect-free preflight before the managed root or daemon.lock exists.
    kanto_runtime::resources::ensure_supported_installation_configuration(&data_dir)?;
    let directory = Arc::new(Directory::open(&data_dir)?);
    let port = match std::env::var("KANTO_DAEMON_PORT") {
        Ok(value) => value.parse::<u16>()?,
        Err(std::env::VarError::NotPresent) => DEFAULT_PORT,
        Err(error) => return Err(error.into()),
    };
    ensure!(port > 0, "Managed daemon port must be nonzero.");
    if let Ok(configured) = std::env::var("KANTO_PUBLIC_ORIGIN") {
        let expected = HttpPolicy::new(&format!("http://localhost:{port}"))?;
        ensure!(
            HttpPolicy::new(&configured)?.origin() == expected.origin(),
            "Managed daemon requires its localhost origin; use standalone hosting for other origins."
        );
    }
    tokio::runtime::Runtime::new()?.block_on(run(directory, port, host::ssr_frontend(app)))
}

fn optional_ipv6_unavailable(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::AddrNotAvailable
        || error
            .raw_os_error()
            .is_some_and(|code| no_address_family().contains(&code))
}

/// The errors a host without IPv6 gives for an IPv6 socket.
#[cfg(unix)]
fn no_address_family() -> [i32; 2] {
    [
        rustix::io::Errno::AFNOSUPPORT.raw_os_error(),
        rustix::io::Errno::PROTONOSUPPORT.raw_os_error(),
    ]
}

/// WSAEAFNOSUPPORT and WSAEPROTONOSUPPORT.
#[cfg(windows)]
fn no_address_family() -> [i32; 2] {
    [10047, 10043]
}

pub(crate) async fn run(
    directory: Arc<Directory>,
    port: u16,
    frontend: host::Frontend,
) -> Result<()> {
    let signal = shutdown_signal()?;
    tokio::pin!(signal);
    // The same secured `daemon.lock` gate standalone hosting takes, before any
    // bootstrap or pending database transition. It stays locked through owned
    // cleanup and is attached to the runtime handles below.
    let authority = InstallationAuthority::acquire_at(Arc::clone(&directory))?;
    // Bind before migrations or bootstrap. A foreign port cannot cause a second
    // executor/store to begin work, nor is it sent credentials during readiness.
    let tcp = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .context("Cannot bind daemon port; no alternate port will be selected.")?;
    // IPv6 loopback is optional: a host without that address family still serves
    // IPv4 and the private socket. Any other failure, including another process
    // already holding this port on IPv6, still stops startup.
    let tcp6 = match tokio::net::TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
        Ok(listener) => Some(listener),
        Err(error) if optional_ipv6_unavailable(&error) => None,
        Err(error) => return Err(error).context("Cannot bind IPv6 localhost daemon port."),
    };
    let startup_deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let resources = tokio::time::timeout_at(startup_deadline, open_resources(&authority))
        .await
        .context(
            "Canonical store startup timed out. If you moved attachment files, start once with --standalone to finish checking them.",
        )??;
    let owner_configured = tokio::time::timeout_at(
        startup_deadline,
        resources.store.identity().owner_configured(),
    )
    .await
    .context("Identity startup timed out.")??;
    if signal.as_mut().now_or_never().is_some() {
        return Ok(());
    }
    if !owner_configured {
        resources
            .store
            .identity()
            .ensure_initialization_token(&directory.path)?;
        eprintln!(
            "First-owner proof is in {}. Enter it in setup; do not share or log it.",
            directory.path.join("initialization-token").display()
        );
    }
    // Chat connectors run on Linux only for now; elsewhere the daemon serves
    // without them, as standalone hosting does.
    #[cfg(target_os = "linux")]
    let (resources, connectors) = connectors::install(resources).await?;
    if signal.as_mut().now_or_never().is_some() {
        return Ok(());
    }
    let security = HttpState::new(
        &resources.store,
        directory.path.clone(),
        &format!("http://localhost:{port}"),
    )?;
    let origin = security.origin().to_owned();
    let (stop, _) = watch::channel(false);
    let state = State {
        ready: DaemonReady {
            api_version: API_VERSION,
            installation_id: directory.identity()?,
            instance_id: format!("{:032x}", rand::random::<u128>()),
            origin: origin.clone(),
            setup_required: !owner_configured,
        },
        identity: resources.store.identity().clone(),
        shutdown: stop.clone(),
    };
    // Local-only routes refuse every caller without the private-socket marker.
    let services = Router::new()
        .route("/api/daemon/ready", post(ready))
        .route("/api/daemon/session", post(session))
        .route("/api/daemon/shutdown", post(shutdown))
        .route(
            "/api/daemon/local-session",
            post(local_sign_in::local_session),
        )
        .route("/api/daemon/web-link", post(local_sign_in::web_link))
        .merge(local_sign_in::routes());
    #[cfg(feature = "iroh")]
    let services = services.route("/api/daemon/bootstrap-ticket", post(bootstrap_ticket));
    let services = services.layer(Extension(state));
    // The engine's MCP route (harness_mcp) exists on Linux only, like in lifecycle.rs.
    #[cfg(target_os = "linux")]
    let security = {
        let mut security = security;
        let endpoint = security
            .policy
            .engine_endpoint(tcp.local_addr()?)
            .context("SDK MCP requires a listener reachable on 127.0.0.1 or ::1.")?;
        let _ = resources.handles.engine_endpoint.set(endpoint);
        security
    };
    // Language servers run on Unix only for now.
    #[cfg(unix)]
    let languages = host::LanguageRuntime::new(&resources, &security)?;
    let app = host::router_with(frontend, resources.clone(), security, services);
    #[cfg(unix)]
    let app = languages.attach(app);
    #[cfg(target_os = "linux")]
    let app = app.layer(Extension(connectors.as_ref().clone()));
    #[cfg(target_os = "linux")]
    let app = connectors::with_hook_capabilities(app, &resources);
    // Bind the private socket before starting machine ingress or the task
    // dispatcher: a failure here returns with no owned background work or Iroh
    // endpoint to leak. A stale socket file or pipe record after such a failure
    // is replaced by the next actual lock holder.
    let private = bind_private_socket(&directory)?;
    #[cfg(feature = "iroh")]
    let iroh = tokio::time::timeout(
        Duration::from_secs(5),
        kanto_api::iroh_runtime::native::start_server(resources.clone(), app.clone(), &origin),
    )
    .await
    .context("Machine ingress startup timed out.")??;
    #[cfg(feature = "iroh")]
    let app = iroh.with_machine_ingress(app);
    // Capture the owner-injected router for in-process SSR only after the machine
    // layer is installed, so SSR calls see the same routes as HTTP callers. In-process
    // requests re-enter the gate and share the same language Arc.
    let app = crate::presentation::attach(app);
    let private_app = app.clone().layer(Extension(LocalIngress));
    if signal.as_mut().now_or_never().is_some() {
        #[cfg(feature = "iroh")]
        let machine = bounded_machine_shutdown(iroh.shutdown()).await;
        let cleanup = remove_private_socket(&directory);
        #[cfg(feature = "iroh")]
        return finish_cleanup(machine, [cleanup]);
        #[cfg(not(feature = "iroh"))]
        return cleanup;
    }
    // The dispatcher starts only after every fallible identity/ingress/socket
    // step, so a startup failure cannot leak its background discovery loop.
    // Every later exit, including a serve error, stops it through
    // `stop_owned_work` before the installation lock is released.
    #[cfg(target_os = "linux")]
    let dispatchers = start_dispatchers(&resources, connectors).await;
    #[cfg(not(target_os = "linux"))]
    let dispatchers = crate::lifecycle::task_dispatcher(&resources);
    let tasks = match dispatchers {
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
    eprintln!("Kanto Bot runtime listening at {origin}");
    let servers = async {
        // Both network families and private native ingress share this exact app.
        tokio::try_join!(
            async {
                axum::serve(tcp, app.clone())
                    .with_graceful_shutdown(stopped(stop.subscribe()))
                    .await
            },
            async {
                match tcp6 {
                    Some(listener) => {
                        axum::serve(listener, app.clone())
                            .with_graceful_shutdown(stopped(stop.subscribe()))
                            .await
                    }
                    None => Ok(()),
                }
            },
            async {
                axum::serve(private, private_app)
                    .with_graceful_shutdown(stopped(stop.subscribe()))
                    .await
            },
        )
    };
    tokio::pin!(servers);
    let finished = tokio::select! {
        biased;
        _ = &mut signal => None,
        _ = stopped(stop.subscribe()) => None,
        result = &mut servers => Some(result),
    };
    // Close the owned gate on EVERY exit, including serve errors, before
    // waiting for live response bodies. Language/PTY/provider work cannot keep
    // ingress drain waiting until cleanup is finally allowed to start.
    resources.handles.lifecycle.request_stop();
    stop.send_replace(true);
    let draining = async {
        match finished {
            Some(result) => result,
            None => tokio::time::timeout(INGRESS_DRAIN_BOUND, &mut servers)
                .await
                .unwrap_or_else(|_| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Daemon ingress did not drain within shutdown bound.",
                    ))
                }),
        }
    };
    #[cfg(unix)]
    let language = languages.shutdown(OWNED_SHUTDOWN_BOUND);
    #[cfg(not(unix))]
    let language = std::future::ready(Result::<()>::Ok(()));
    let (drained, owned, language) = tokio::join!(
        draining,
        stop_owned_work(&resources, tasks, OWNED_SHUTDOWN_BOUND),
        language,
    );
    #[cfg(feature = "iroh")]
    let machine = bounded_machine_shutdown(iroh.shutdown()).await;
    // The lock remains held until all ingress has stopped.
    finish_cleanup(
        owned.map(drop),
        [
            language,
            drained.map(drop).context("Daemon ingress shutdown failed."),
            #[cfg(feature = "iroh")]
            machine,
            remove_private_socket(&directory),
        ],
    )
}

/// The private socket file, readable and writable by the owner only.
#[cfg(unix)]
fn bind_private_socket(directory: &Directory) -> Result<PrivateSocket> {
    use std::os::unix::fs::PermissionsExt;
    let socket = directory.socket_path();
    directory.remove_stale_socket()?;
    let listener = tokio::net::UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(PrivateSocket::new(listener))
}

/// A pipe with a fresh random name, published in the owner-only data folder
/// only once it exists, so a client never finds a name nobody serves yet.
#[cfg(windows)]
fn bind_private_socket(directory: &Directory) -> Result<PrivateSocket> {
    let name = kanto_platform::local_pipe::new_name(rand::random());
    let private = PrivateSocket::bind(name).context("Could not create the daemon pipe.")?;
    directory.publish_pipe_name(private.name())?;
    Ok(private)
}

#[cfg(unix)]
fn remove_private_socket(directory: &Directory) -> Result<()> {
    match std::fs::remove_file(directory.socket_path()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Could not remove the daemon socket."),
    }
}

#[cfg(windows)]
fn remove_private_socket(directory: &Directory) -> Result<()> {
    directory
        .remove_pipe_name()
        .context("Could not remove the daemon pipe record.")
}
