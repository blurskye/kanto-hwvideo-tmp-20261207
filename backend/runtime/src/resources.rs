//! Owns one runtime's storage, credentials, blob and provider handles, locks and background tasks.
//! The daemon uses `RuntimeResources::open_exclusive` to open them once and
//! `run_context` to supply them to execution.
//! `RuntimeLifecycle::spawn` tracks owned work, and `shutdown_owned_work` stops
//! and joins it before the installation locks can be released.
//! It does not serve HTTP requests or implement the agent loop; the API and
//! `runs` own those jobs.

use crate::attachments::blob_store::BlobStore;
use crate::credentials::store::CredentialStore;
use crate::credentials::CredentialCustody;
use crate::providers::inference::session;
use crate::storage::db::StoreLease;
use crate::storage::installed::DurableStore;
use anyhow::Context as _;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Notify};
use tokio::task::{AbortHandle, JoinHandle};

// The recognizable work an owned background task carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnedWork {
    // One accepted attempt's supervision and settlement loop.
    Execution,
    // One provider stream feeding an accepted attempt.
    ProviderStream,
    // One bounded call socket actor, independent of run/workers.
    RealtimeSession,
    // An effect that must confirm its own cleanup, such as a command scope.
    Effect,
    // Dispatched Git mutations own their bounded cleanup through shutdown.
    GitMerge,
    // The SQLite write of a single-use credential already returned by a provider.
    AccountRotation,
}

// What the bounded shutdown actually observed. Counts are tasks, not IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShutdownReport {
    pub admission_quiesced: bool,
    pub completed: usize,
    pub executions_aborted: usize,
    pub provider_tasks_aborted: usize,
    pub effects_aborted: usize,
    // Tasks that still had not finished after abort was delivered and the
    // bounded join window expired. Their cleanup was not observed.
    pub unjoined: usize,
    // True when at least one still-registered task received an abort instead
    // of stopping cooperatively. For running blocking work this is only an
    // abort request, NOT physical stop; unjoined remains until real completion.
    pub forced_stop: bool,
    // True when an internal lock was poisoned during shutdown. The affected
    // state was recovered, but the report is never claimed clean.
    pub lock_poisoned: bool,
    // Accepted executions that had to be physically aborted. Their durable
    // state may remain active and ambiguous for the next recovery pass.
    pub interrupted_runs: Vec<String>,
}

mod background;
mod configuration;
mod context;
pub(crate) use background::DispatchLoop;
mod lifecycle;
mod opening;
mod shutdown;

pub use configuration::ensure_supported_installation_configuration;
use configuration::environment_value;

struct AdmissionState {
    stopping: bool,
    admitted: usize,
}

struct OwnedTask {
    work: OwnedWork,
    run_id: Option<String>,
    abort: AbortHandle,
    // Set once shutdown delivered an abort; keeps the report from
    // double-counting a task and from claiming an unobserved join.
    aborted: bool,
}

#[derive(Default)]
struct TaskRegistry {
    tasks: HashMap<u64, OwnedTask>,
    #[cfg(target_os = "linux")]
    terminal_cleanups: usize,
    // Tasks whose owned future actually returned `Ready` and were never
    // aborted. Monotonic; shutdown reports the delta observed during its own
    // run.
    cooperatively_completed: usize,
}

// One runtime's admission gate and owned background tasks. Concrete and
// per-instance: an isolated runtime sharing the executor is unaffected.
pub struct RuntimeLifecycle {
    admission: Mutex<AdmissionState>,
    stop: watch::Sender<bool>,
    admission_idle: Notify,
    registry: Mutex<TaskRegistry>,
    tasks_idle: Notify,
    next_task: AtomicU64,
    // Set when a lock is poisoned. The state is recovered from the poisoned
    // guard instead of defaulted, and shutdown reports it rather than
    // pretending the affected cleanup drained.
    poisoned: AtomicBool,
    // Cooperative-completion watermark captured at the exact moment the gate
    // first closed, under the same admission lock that freezes registration.
    // Every completion after that boundary belongs to the stop that woke it,
    // so the first shutdown reports exact counts without a sampling race.
    // Sentinel `usize::MAX` means no stop has been requested yet.
    stop_completed_baseline: AtomicUsize,
    // Total cooperative completions already accounted in a shutdown report.
    // A repeated shutdown measures from this watermark instead of
    // double-reporting earlier completions.
    completed_reported: AtomicUsize,
    // Whether any shutdown report has been produced for this runtime.
    shutdown_reported: AtomicBool,
    // The installation gate this runtime's owned work must outlive. Bound by
    // `RuntimeResources::open_exclusive` to the same `Arc` as the handles, so
    // a spawned effect keeps the lock until its future is actually dropped
    // even when composition releases its own handles and authority early.
    installation: Mutex<Option<Arc<InstallationLease>>>,
    // An unjoined task keeps the canonical store locked after composition drops.
    store_lease: Mutex<Option<Arc<StoreLease>>>,
    command_vault: std::sync::OnceLock<crate::storage::db::Database>,
    // Bounded file-effect capacity is runtime-local; disposable fixtures and
    // unrelated installations cannot starve one another through a global gate.
    file_capacity: Arc<tokio::sync::Semaphore>,
    #[cfg(target_os = "linux")]
    pub(crate) containers: crate::execution::engine::podman::Pool,
    pub(crate) local_embedding: crate::memory::embedding::LocalModel,
    #[cfg(all(unix, any(test, feature = "test-support")))]
    file_probe: Mutex<Option<Arc<crate::projects::effect::Probe>>>,
    #[cfg(all(target_os = "linux", test))]
    command_probe: Mutex<Option<Arc<crate::execution::command::Probe>>>,
}

// One reserved admission slot; dropping it releases the slot.
pub struct Admission {
    owner: Arc<RuntimeLifecycle>,
}

// The installation gate an installed runtime holds for its whole lifetime.
// Daemon composition locks the secured `daemon.lock` owner in the explicit
// installation directory and hands the locked file here *before* the
// canonical store is opened. Every `RuntimeHandles` clone (and therefore every
// request scope and owned task) keeps the lease alive, so a lock cannot be
// released while old work still reads the store it guards. Isolated in-memory
// fixtures have no lease.
pub struct InstallationLease {
    file: std::fs::File,
}

// One runtime's mutable operational resources.
#[derive(Clone)]
pub struct RuntimeHandles {
    // Local MCP servers shared across runs and stopped with this runtime.
    pub mcp_stdio: Arc<crate::integrations::mcp::stdio::Pool>,
    // Ephemeral supervised host terminals, never a process-global pool.
    #[cfg(target_os = "linux")]
    pub terminals: Arc<crate::execution::terminal::TerminalPool>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub jobs: Arc<crate::execution::command::jobs::Jobs>,
    // Managed browser sessions, one per owner and profile, owned by this runtime.
    pub browsers: Arc<crate::browser::sessions::Sessions>,
    #[cfg(target_os = "linux")]
    pub(crate) desktops: Arc<crate::desktops::Desktops>,
    // Run-scoped external engine observation capabilities. No global pool,
    // cookie/login fallback, alternate store or independent executor.
    #[cfg(target_os = "linux")]
    pub engine_plugins: crate::harness_mcp::http::Registry,
    // The editor's language servers, installed by the API host that owns them.
    // Empty where no host runs, so the agent's code tools report no server.
    #[cfg(unix)]
    pub language: Arc<std::sync::OnceLock<Arc<crate::projects::language::LanguageService>>>,
    // Where an engine process reaches this runtime's MCP route. The host sets
    // it once it knows its own origin; without it engines get no Kanto tools.
    pub engine_endpoint: Arc<std::sync::OnceLock<String>>,
    // Immutable content storage for authorized attachments.
    pub blobs: BlobStore,
    // Bounded provider websocket sessions for this runtime.
    pub provider_sessions: Arc<session::Pool>,
    // The installed runtime's single provider credential-operation guard.
    // Shared with the `DurableStore` the composition root supplied.
    pub provider_operations: Arc<tokio::sync::Mutex<()>>,
    // In-process run-owner bookkeeping for this runtime. Durable lifecycle and
    // the run-owner file lock remain the admission authority.
    pub running_runs: Arc<Mutex<HashSet<String>>>,
    pub(crate) questions: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    // Per-runtime admission gate and owned background tasks.
    pub lifecycle: Arc<RuntimeLifecycle>,
    // Exclusive installation gate for a real installed runtime. Cloned into
    // every owned task context so unjoined work cannot outlive the authority
    // that guards its canonical store.
    pub installation: Option<Arc<InstallationLease>>,
}

impl RuntimeHandles {
    /// Whether this run's engine tool connection has closed. Engine tool
    /// connections exist on Linux only; elsewhere none ever closes.
    pub(crate) fn engine_intake_closed(&self, run: &str) -> bool {
        #[cfg(target_os = "linux")]
        return self.engine_plugins.intake_closed(run);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = run;
            false
        }
    }

    /// Resolves once this run's engine tool connection closes.
    pub(crate) async fn wait_for_engine_intake_close(&self, run: &str) {
        #[cfg(target_os = "linux")]
        self.engine_plugins.wait_for_intake_close(run).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = run;
            std::future::pending::<()>().await
        }
    }
}

// One installed runtime's owned canonical resources. Daemon composition opens
// them once at an explicit installation root and supplies the clone as a
// request-scoped handle; no process-global store or executor exists.
#[derive(Clone)]
pub struct RuntimeResources {
    pub store: DurableStore,
    // Configuration/effective settings store at the explicit installation root.
    pub credential_store: CredentialStore,
    // Provider-credential custody. A SQLite runtime keeps this beside the real
    // database file (legacy custody); otherwise it is the configuration handle
    // itself, so there is exactly one file lock per real file.
    pub credentials: CredentialCustody,
    pub data_dir: PathBuf,
    // Explicit operator/installation workspace root, when the installed
    // runtime was composed with one. Never derived from a source checkout,
    // home directory or process cwd; consumers fail closed without it.
    // Per-runtime blob store, provider session pool and run-owner guard.
    pub handles: RuntimeHandles,
    // Installed once at the composition root. Adapters capture the original
    // resources before this field is set, avoiding a resource/adapter cycle.
    pub hook_installation: Option<crate::hooks::HookInstallation>,
}

#[cfg(all(test, unix))]
mod file_effect_tests;

#[cfg(all(test, unix))]
mod tests;
