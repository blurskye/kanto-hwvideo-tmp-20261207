//! Disposable registration composition for downstream HTTP/MCP fixtures.
//! Uses the supplied runtime's real admission, owner and tool scopes; it does
//! not launch an engine, publish observations or settle the accepted attempt.

use super::{Lease, ToolLease};
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::{context::AdmittedRunRequest, coordinator, lifecycle, service},
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::runs::AgentChatIntent;
use std::sync::Arc;

/// Retains the original observation and tool leases without exposing authority.
pub struct RegisteredMcp {
    lease: Lease,
    tools: ToolLease,
    run: String,
    request: AdmittedRunRequest,
}

impl RegisteredMcp {
    pub fn token(&self) -> &str {
        self.tools.token()
    }

    pub fn run_id(&self) -> &str {
        &self.run
    }

    pub fn request(&self) -> &AdmittedRunRequest {
        &self.request
    }

    pub async fn finish(self) -> Result<()> {
        let Self { lease, tools, .. } = self;
        // Close intake, NOT physical custody. The retained original lease still
        // permits canonical settlement of already-accepted effects while both
        // authenticated body waiters wake. Retire it only after tool join.
        lease
            .scope
            .input_closed
            .store(true, std::sync::atomic::Ordering::Release);
        lease.scope.changed.notify_waiters();
        let result = tools.finish().await;
        drop(lease);
        result
    }

    pub async fn admit(
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        intent: AgentChatIntent,
        label: &str,
    ) -> Result<RegisteredMcp> {
        let context = resources
            .run_context()
            .with_authenticated_admission(caller.clone());
        let accepted =
            crate::configuration::chat_budget::queue_saved_chat_fixture(&context, intent, label)
                .await?;
        let owner = coordinator::try_acquire_run_owner(&resources.data_dir, &accepted.run_id)?
            .context("Disposable MCP run already has an active backend owner.")?;
        ensure!(
            lifecycle::mark_running(&resources.store.database, &accepted.run_id).await?,
            "Disposable MCP run could not enter Running."
        );
        let request = service::load_execution(&resources.store.database, &accepted.run_id)
            .await?
            .context("Original admitted MCP request is unavailable.")?
            .1;
        let context = context.with_run_owner(Some(owner.clone()));
        let mut lease = resources
            .handles
            .engine_plugins
            .register(
                resources,
                caller,
                &accepted.run_id,
                &request,
                owner,
                "native-http-fixture",
            )
            .await?;
        let directory = match request.project_directory_id() {
            Some(id) => Some((
                id.to_owned(),
                Arc::new(
                    crate::bots::grants::frozen_directory(
                        &resources.store.database,
                        &resources.data_dir,
                        caller.principal().user_id(),
                        &request,
                        id,
                    )
                    .await?,
                ),
            )),
            None => None,
        };
        let tools = crate::projects::lease::scope(directory, async {
            let hooks = coordinator::hooks_for_run(&context, &request, &accepted.run_id).await?;
            crate::hooks::native::scope(hooks, lease.enable_tools()).await
        })
        .await?;
        Ok(RegisteredMcp {
            lease,
            tools,
            run: accepted.run_id,
            request,
        })
    }
}

/// Probe the existing physical owner lock, immediately releasing any new claim.
pub fn owner_held(resources: &RuntimeResources, run: &str) -> Result<bool> {
    let owner = coordinator::try_acquire_run_owner(&resources.data_dir, run)?;
    let held = owner.is_none();
    drop(owner);
    Ok(held)
}
