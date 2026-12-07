//! Per-run capability registry for the scoped MCP tool route.
//! No HTTP admission, generation, steering, settlement or alternative writer.
use super::id;
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::{context::AdmittedRunRequest, coordinator::RunOwner},
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
};

/// Largest MCP request body the route accepts.
// A 512 KiB file-tool argument can expand sixfold when JSON-escaped.
pub const MCP_BODY_LIMIT: usize = 4 * 1024 * 1024;
pub(super) const RPC_FRAME_LIMIT: usize = 256 * 1024;
// Leave room for the JSON-RPC envelope and request ID.
const TOOL_RESULT_LIMIT: usize = RPC_FRAME_LIMIT - 1024;
// Leave room for the result envelope around one JSON-encoded text block.
const TOOL_RESULT_TEXT_LIMIT: usize = TOOL_RESULT_LIMIT - 64;
const COUNT_LIMIT: usize = 256;

#[cfg(all(unix, any(test, feature = "test-support")))]
pub mod fixture;
mod mcp;
pub(crate) use mcp::ToolLease;
pub use mcp::{McpRequest, McpRequestProof, McpResponse, MCP_PROTOCOL_VERSION};

const PROVIDER_SESSION: &str = "provider-session";

/// Who an engine's MCP route acts for. A live caller is the session or device
/// that admitted the run. A run the dispatcher or scheduler starts has none, so
/// its route acts for the principal frozen in its request, and each call checks
/// the run's durable state beside the existing checks instead of a caller.
enum Actor {
    Caller(Box<AuthenticatedCaller>),
    Dispatched { principal: String },
}

impl Actor {
    fn principal(&self) -> &str {
        match self {
            Self::Caller(caller) => caller.principal().user_id(),
            Self::Dispatched { principal } => principal.as_str(),
        }
    }
    fn runtime_matches(&self, resources: &RuntimeResources) -> bool {
        match self {
            Self::Caller(caller) => caller.runtime_matches(resources),
            // The registry identity checked at each entry point binds the grant to this runtime.
            Self::Dispatched { .. } => true,
        }
    }
    /// The caller tool calls pass to the workers they start. A dispatched run
    /// passes none, so its workers never inherit its grant.
    fn caller(&self) -> Option<&AuthenticatedCaller> {
        match self {
            Self::Caller(caller) => Some(caller.as_ref()),
            Self::Dispatched { .. } => None,
        }
    }
    /// A dispatched run's live checks are the durable ones next to each call:
    /// `require_current_authority`, `original_authority::current_in` and
    /// `scoped_state_in` must all hold before any effect.
    async fn verify(&self) -> Result<()> {
        match self {
            Self::Caller(caller) => caller.verify().await,
            Self::Dispatched { .. } => Ok(()),
        }
    }
    async fn verify_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> Result<()> {
        match self {
            Self::Caller(caller) => caller.verify_in_transaction(tx).await,
            Self::Dispatched { .. } => Ok(()),
        }
    }
    async fn verify_retained_observation_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> Result<()> {
        match self {
            Self::Caller(caller) => caller.verify_retained_observation_in_transaction(tx).await,
            Self::Dispatched { .. } => Ok(()),
        }
    }
}
struct Scope {
    resources: RuntimeResources,
    actor: Actor,
    run: String,
    session: String,
    request: AdmittedRunRequest,
    owner: Arc<RunOwner>,
    closed: AtomicBool,
    input_closed: AtomicBool,
    registered: AtomicBool,
    tools: std::sync::OnceLock<Arc<mcp::Tools>>,
    changed: tokio::sync::Notify,
}
impl Scope {
    async fn verify_received_in(&self, tx: &mut crate::storage::db::Transaction<'_>) -> Result<()> {
        self.verify_owned_result_in(tx).await?;
        self.actor
            .verify_retained_observation_in_transaction(tx)
            .await?;
        ensure!(
            crate::storage::db::queries::runs::original_authority::current_in(
                tx,
                &self.run,
                &self.request
            )
            .await?,
            "Original plugin evidence authority changed."
        );
        Ok(())
    }

    /// A retained call owner may record what happened after logout or revocation.
    /// This does not authorize dispatch or delivery through the closed route.
    async fn verify_owned_result_in(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> Result<()> {
        ensure!(
            self.registered.load(Ordering::Acquire)
                && !self.closed.load(Ordering::Acquire)
                && self.actor.runtime_matches(&self.resources),
            "Original plugin evidence owner is closed or replaced."
        );
        self.owner.verify_run(&self.resources.data_dir, &self.run)?;
        ensure!(
            crate::storage::db::queries::runs::engine_observation::scope_current_in(
                tx,
                &self.run,
                PROVIDER_SESSION,
                &self.session
            )
            .await?,
            "Original native observation binding changed."
        );
        let state = crate::storage::db::queries::runs::observation::scoped_state_in(
            tx,
            self.actor.principal(),
            &self.run,
        )
        .await?;
        ensure!(
            matches!(state.as_deref(), Some("running" | "cancelling")),
            "Plugin evidence cannot follow canonical terminal settlement."
        );
        self.owner.verify_run(&self.resources.data_dir, &self.run)?;
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "Original plugin evidence owner is closed."
        );
        Ok(())
    }
    async fn verify(&self) -> Result<()> {
        self.verify_with_binding(true).await
    }
    async fn verify_with_binding(&self, require_binding: bool) -> Result<()> {
        ensure!(
            !require_binding || self.registered.load(Ordering::Acquire),
            "Original plugin registration has not completed."
        );
        ensure!(
            !self.closed.load(Ordering::Acquire) && !self.input_closed.load(Ordering::Acquire),
            "Original plugin observation owner is closed."
        );
        ensure!(
            self.actor.runtime_matches(&self.resources),
            "Plugin belongs to another runtime."
        );
        self.owner.verify_run(&self.resources.data_dir, &self.run)?;
        self.actor.verify().await?;
        crate::runs::service::require_current_authority(&self.resources.store.database, &self.run)
            .await?;
        // A fresh SAME transaction binds phase, exact original snapshot and
        // caller epochs after the awaited service reads; no older SQLite view
        // or fresh equal-principal login can revive the accepted execution.
        let mut current = self.resources.store.database.transaction().await?;
        self.actor.verify_in_transaction(&mut current).await?;
        if require_binding {
            ensure!(
                crate::storage::db::queries::runs::engine_observation::scope_current_in(
                    &mut current,
                    &self.run,
                    PROVIDER_SESSION,
                    &self.session
                )
                .await?,
                "Original native observation binding changed."
            );
        }
        ensure!(
            crate::storage::db::queries::runs::original_authority::current_in(
                &mut current,
                &self.run,
                &self.request
            )
            .await?,
            "Original plugin run authority is missing, revoked or changed."
        );
        ensure!(
            crate::storage::db::queries::runs::observation::scoped_state_in(
                &mut current,
                self.actor.principal(),
                &self.run
            )
            .await?
            .as_deref()
                == Some("running"),
            "Plugin run is no longer Running."
        );
        self.actor.verify_in_transaction(&mut current).await?;
        self.owner.verify_run(&self.resources.data_dir, &self.run)?;
        ensure!(
            !self.closed.load(Ordering::Acquire)
                && !self.input_closed.load(Ordering::Acquire)
                && !self.resources.handles.lifecycle.is_stopping(),
            "Original plugin observation owner is closed or stopped."
        );
        Ok(())
    }
}

/// ONE per RuntimeHandles, shared with the API. Weak entries cannot keep a
/// dropped engine lease, installation resources or the registry itself alive.
#[derive(Clone, Default)]
pub struct Registry(Arc<Mutex<HashMap<String, Weak<Scope>>>>);
impl Registry {
    /// Runtime-only: caller data, HTTP JSON and account logins cannot mint this.
    /// Retain the exact admitted execution/physical run owner; no new admission
    /// or reconstructed lease, and no change to provider/tool attempt counters.
    pub(crate) async fn register(
        &self,
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        run: &str,
        request: &AdmittedRunRequest,
        owner: Arc<RunOwner>,
        session: &str,
    ) -> Result<Lease> {
        self.register_actor(
            resources,
            Actor::Caller(Box::new(caller.clone())),
            run,
            request,
            owner,
            session,
        )
        .await
    }

    /// A run the dispatcher or scheduler starts has no live caller. Its route acts
    /// for the principal frozen in its request, and each call checks the run's
    /// durable state. Only this runtime's own start path reaches this entry point.
    pub(crate) async fn register_dispatched(
        &self,
        resources: &RuntimeResources,
        run: &str,
        request: &AdmittedRunRequest,
        owner: Arc<RunOwner>,
        session: &str,
    ) -> Result<Lease> {
        let principal = request
            .execution_principal
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Dispatched run has no principal."))?;
        self.register_actor(
            resources,
            Actor::Dispatched { principal },
            run,
            request,
            owner,
            session,
        )
        .await
    }

    async fn register_actor(
        &self,
        resources: &RuntimeResources,
        actor: Actor,
        run: &str,
        request: &AdmittedRunRequest,
        owner: Arc<RunOwner>,
        session: &str,
    ) -> Result<Lease> {
        id(run)?;
        id(session)?;
        ensure!(
            Arc::ptr_eq(&self.0, &resources.handles.engine_plugins.0)
                && actor.runtime_matches(resources),
            "Plugin registration belongs to another runtime."
        );
        let frozen = match &actor {
            Actor::Caller(caller) => {
                crate::runs::service::load_authorized_execution(
                    &resources.store.database,
                    caller.principal(),
                    run,
                )
                .await?
            }
            Actor::Dispatched { .. } => {
                // No live caller: the run's current authority is checked from durable
                // state, and the stored request must be the one it was admitted with.
                crate::runs::service::require_current_authority(&resources.store.database, run)
                    .await?;
                crate::runs::service::load_execution(&resources.store.database, run).await?
            }
        }
        .ok_or_else(|| anyhow::anyhow!("Original admitted plugin run is unavailable."))?;
        ensure!(
            frozen.1 == *request
                && request.execution_principal.as_deref() == Some(actor.principal()),
            "Plugin registration does not match the original admitted request."
        );
        let scope = Arc::new(Scope {
            resources: resources.clone(),
            actor,
            run: run.into(),
            session: session.into(),
            request: request.clone(),
            owner,
            closed: AtomicBool::new(false),
            input_closed: AtomicBool::new(false),
            registered: AtomicBool::new(false),
            tools: Default::default(),
            changed: Default::default(),
        });
        scope.verify_with_binding(false).await?;
        {
            let mut registry = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("Plugin registry ownership poisoned."))?;
            registry.retain(|_, entry| entry.strong_count() > 0);
            ensure!(
                registry.len() < COUNT_LIMIT
                    && !registry
                        .values()
                        .filter_map(Weak::upgrade)
                        .any(|s| s.run == run),
                "An original plugin owner already exists or the registry is full."
            );
            // Failed registration drops the scope; dead weak slots are reclaimed.
            registry.insert(run.to_owned(), Arc::downgrade(&scope));
        };
        // No registry mutex or native/network wait inside the canonical writer.
        // Freeze once after acquiring the SAME writer and rechecking the actual
        // accepted principal/epochs/snapshot/phase/physical owner.
        let mut tx = resources.store.database.write_transaction().await?;
        scope.actor.verify_in_transaction(&mut tx).await?;
        ensure!(
            crate::storage::db::queries::runs::original_authority::current_in(
                &mut tx, run, request
            )
            .await?,
            "Original observer registration authority changed."
        );
        ensure!(
            crate::storage::db::queries::runs::observation::scoped_state_in(
                &mut tx,
                scope.actor.principal(),
                run
            )
            .await?
            .as_deref()
                == Some("running"),
            "Observer registration requires its original Running attempt."
        );
        scope.owner.verify_run(&resources.data_dir, run)?;
        crate::storage::db::queries::runs::engine_observation::bind_scope_in(
            &mut tx,
            run,
            PROVIDER_SESSION,
            session,
        )
        .await?;
        scope.actor.verify_in_transaction(&mut tx).await?;
        scope.owner.verify_run(&resources.data_dir, run)?;
        tx.commit().await?;
        scope.verify_with_binding(false).await?;
        scope.registered.store(true, Ordering::Release);
        scope.verify().await?;
        Ok(Lease { scope })
    }
}

/// The session that registered a run holds this lease. Dropping it closes the
/// run's tool route.
pub(crate) struct Lease {
    scope: Arc<Scope>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.scope.closed.store(true, Ordering::Release);
        self.scope.changed.notify_waiters();
    }
}
