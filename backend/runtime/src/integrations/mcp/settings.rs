//! Revisioned MCP settings, protected credentials and shared tool validation for HTTP and stdio.
use super::{streamable_http::Session, DispatchGuard};
use crate::credentials::scrub::{RedactionCollision, Scrubber};
pub use crate::storage::db::queries::mcp_settings::RevisionConflict;
use crate::{
    configuration::network::{CapturedHttpClient, NetworkSettings, NetworkTarget},
    credentials::{
        named::{NamedSecrets, SecretEnvironment},
        CredentialCustody,
    },
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{
        queries::{credentials::named as authority, mcp_settings as q},
        Database, Transaction,
    },
};
use kanto_contracts::{
    mcp::{McpResult, McpToolSummary},
    mcp_settings::*,
    network_settings::NetworkScope,
    secrets::{SecretConsumerKind, SecretRef},
};
use std::time::Duration;

mod import;

#[derive(Debug)]
pub enum Failure {
    Invalid,
    Forbidden,
    Unconfirmed,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Invalid MCP settings.",
            Self::Forbidden => "MCP settings are not authorized.",
            Self::Unconfirmed => {
                "Couldn't confirm discovery. Check its status before trying again."
            }
        })
    }
}

impl std::error::Error for Failure {}

#[derive(Clone)]
pub struct McpSettings {
    database: Database,
    custody: CredentialCustody,
    stdio: std::sync::Arc<super::stdio::Pool>,
    data_dir: std::path::PathBuf,
}
impl McpSettings {
    pub fn new(
        database: Database,
        custody: CredentialCustody,
        stdio: std::sync::Arc<super::stdio::Pool>,
        data_dir: std::path::PathBuf,
    ) -> Self {
        Self {
            database,
            custody,
            stdio,
            data_dir,
        }
    }
    fn changed(tx: &mut crate::storage::db::Transaction<'_>, p: &Principal) {
        use kanto_contracts::events::{AppEvent, ChangeDomain};
        tx.publish(
            p.user_id(),
            AppEvent::DataChanged {
                domain: ChangeDomain::Extensions,
            },
        );
    }

    async fn commit_settings(
        &self,
        tx: Transaction<'_>,
        principal: &str,
        retire: Option<(&str, i64)>,
    ) -> anyhow::Result<()> {
        let Some((id, revision)) = retire else {
            return tx.commit().await;
        };
        let settings = self.stdio.settings_commit.lock().await;
        tx.commit().await?;
        let stop = self.stdio.remove(principal, id, revision);
        drop(settings);
        stop.await;
        Ok(())
    }

    pub async fn list(&self, p: &Principal, after: Option<&str>) -> anyhow::Result<McpPage> {
        let mut tx = self.database.transaction().await?;
        authorize_settings(&mut tx, p.user_id(), None).await?;
        let page = q::list(&mut tx, p.user_id(), after.unwrap_or("")).await?;
        tx.commit().await?;
        Ok(page)
    }
    pub async fn save(
        &self,
        caller: &AuthenticatedCaller,
        r: SaveMcpServer,
    ) -> anyhow::Result<McpServerView> {
        validate(&r.definition).map_err(|_| Failure::Invalid)?;
        anyhow::ensure!(q::definition_fits_page(&r.definition)?, Failure::Invalid);
        let p = caller.principal();
        caller.require_resources(&self.database, p.user_id(), &self.custody)?;
        caller.verify().await?;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        authorize_settings(&mut tx, p.user_id(), project(&r.definition)).await?;
        let view = q::save(&mut tx, p.user_id(), &r).await?;
        let retired = r
            .expected_revision
            .filter(|rev| *rev != view.reference.revision);
        if retired.is_some() || r.expected_revision.is_none() {
            Self::changed(&mut tx, p);
        }
        self.commit_settings(
            tx,
            p.user_id(),
            retired.map(|rev| (r.definition.id.as_str(), rev)),
        )
        .await?;
        q::settings_view(view)
    }
    pub async fn configure(
        &self,
        caller: &AuthenticatedCaller,
        r: ConfigureMcpServer,
    ) -> anyhow::Result<McpServerView> {
        let p = caller.principal();
        caller.require_resources(&self.database, p.user_id(), &self.custody)?;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        authorize_settings(&mut tx, p.user_id(), None).await?;
        let row = q::load(&mut tx, p.user_id(), &r.reference.id)
            .await?
            .ok_or(RevisionConflict)?;
        anyhow::ensure!(
            row.reference == r.reference
                && r.expected_discovery
                    .is_none_or(|state| state == row.discovery),
            RevisionConflict
        );
        let mut seen = std::collections::BTreeSet::new();
        anyhow::ensure!(
            r.allowed_tools.len() <= 256
                && r.allowed_tools
                    .iter()
                    .all(|t| seen.insert(t) && row.tools.iter().any(|known| known.name == *t))
                && (row.discovery == DiscoveryState::Confirmed
                    || r.allowed_tools
                        .iter()
                        .all(|t| row.allowed_tools.contains(t))),
            Failure::Invalid
        );
        let policy =
            crate::storage::db::queries::tool_policy_settings::load(&mut tx, p.user_id()).await?;
        anyhow::ensure!(policy.revision == r.policy_revision, RevisionConflict);
        let before = crate::tools::installed::enabled_count(&mut tx, p.user_id()).await?;
        crate::tools::installed::set_selection(
            &mut tx,
            p.user_id(),
            policy,
            row.tools.iter().map(|tool| {
                (
                    r.reference.tool_policy_key(&tool.name),
                    r.allowed_tools.contains(&tool.name),
                )
            }),
        )
        .await?;
        let view = q::configure(&mut tx, p.user_id(), &r).await?;
        crate::tools::installed::check_limits(&mut tx, p.user_id(), before).await?;
        Self::changed(&mut tx, p);
        self.commit_settings(
            tx,
            p.user_id(),
            (!view.enabled).then_some((r.reference.id.as_str(), r.reference.revision)),
        )
        .await?;
        q::settings_view(view)
    }
    pub async fn remove(&self, caller: &AuthenticatedCaller, r: McpRef) -> anyhow::Result<()> {
        let p = caller.principal();
        caller.require_resources(&self.database, p.user_id(), &self.custody)?;
        caller.verify().await?;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        authorize_settings(&mut tx, p.user_id(), None).await?;
        q::remove(&mut tx, p.user_id(), &r).await?;
        Self::changed(&mut tx, p);
        self.commit_settings(tx, p.user_id(), Some((r.id.as_str(), r.revision)))
            .await?;
        Ok(())
    }
    pub async fn reconcile(&self) -> anyhow::Result<()> {
        q::reconcile(&self.database).await
    }
    pub async fn discovery(
        &self,
        p: &Principal,
        id: &str,
    ) -> anyhow::Result<Option<McpDiscoveryView>> {
        let mut tx = self.database.transaction().await?;
        authorize_settings(&mut tx, p.user_id(), None).await?;
        let view = q::discovery(&mut tx, p.user_id(), id).await?;
        tx.commit().await?;
        Ok(view)
    }
    /// Explicit external metadata effect. Accepted operation ID precedes initialize/discovery.
    pub async fn discover(
        &self,
        caller: &AuthenticatedCaller,
        r: DiscoverMcpTools,
    ) -> anyhow::Result<McpServerView> {
        caller.require_resources(&self.database, caller.principal().user_id(), &self.custody)?;
        anyhow::ensure!(
            crate::policy::settings::safe_id(&r.operation_id),
            Failure::Invalid
        );
        let settings = self.clone();
        let captured = caller.clone();
        // An accepted discovery still records its outcome if the API waiter disconnects.
        caller
            .owner()
            .spawn(crate::resources::OwnedWork::Effect, None, async move {
                settings.discover_owned(&captured, r).await
            })
            .ok_or_else(|| anyhow::anyhow!("Runtime is stopping."))?
            .await?
    }

    async fn discover_owned(
        &self,
        caller: &AuthenticatedCaller,
        r: DiscoverMcpTools,
    ) -> anyhow::Result<McpServerView> {
        let p = caller.principal();
        caller.verify().await?;
        let row = {
            let mut tx = self.database.write_transaction().await?;
            caller
                .verify_in_transaction(&mut tx)
                .await
                .map_err(settings_authority_error)?;
            authorize_settings(&mut tx, p.user_id(), None).await?;
            let row = q::load(&mut tx, p.user_id(), &r.reference.id)
                .await?
                .ok_or(RevisionConflict)?;
            anyhow::ensure!(
                row.reference == r.reference && row.enabled,
                RevisionConflict
            );
            q::claim_discovery(&mut tx, p.user_id(), &r).await?;
            Self::changed(&mut tx, p);
            tx.commit().await?;
            row
        };
        let result = tokio::select! {
            _ = caller.owner().wait_for_stop() => Err(anyhow::anyhow!("Runtime is stopping.")),
            result = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                self.discover_tools(caller, &row),
            ) => result.unwrap_or_else(|_| Err(anyhow::anyhow!("MCP discovery timed out; outcome unknown."))),
        };
        let view = match self
            .settle_discovery(caller, &r, result.as_deref().ok())
            .await
        {
            Ok(view) => view,
            Err(error) => {
                let mut delay = Duration::from_millis(250);
                loop {
                    tokio::select! {
                        _ = caller.owner().wait_for_stop() => break,
                        _ = tokio::time::sleep(delay) => {}
                    }
                    tokio::select! {
                        _ = caller.owner().wait_for_stop() => break,
                        settled = self.settle_discovery(caller, &r, None) => {
                            if settled.is_ok() {
                                break;
                            }
                        }
                    }
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
                return Err(error);
            }
        };
        result?;
        caller.verify().await?;
        view
    }

    async fn settle_discovery(
        &self,
        caller: &AuthenticatedCaller,
        r: &DiscoverMcpTools,
        tools: Option<&[McpToolSummary]>,
    ) -> anyhow::Result<anyhow::Result<McpServerView>> {
        let p = caller.principal();
        let mut tx = self.database.write_transaction().await?;
        // Record unknown after denial, without letting a revoked caller publish metadata.
        let result = match tools {
            Some(tools) => caller.verify_in_transaction(&mut tx).await.map(|()| tools),
            None => Err(anyhow::anyhow!("Discovery outcome is unknown.")),
        };
        q::settle_discovery(&mut tx, p.user_id(), &r, result.ok()).await?;
        Self::changed(&mut tx, p);
        // Read the settled operation and its result together, not an unrelated
        // edit that might commit after discovery.
        let view = async {
            let operation = q::discovery(&mut tx, p.user_id(), &r.operation_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Discovery operation missing."))?;
            anyhow::ensure!(
                operation.reference == r.reference && operation.state == DiscoveryState::Confirmed,
                RevisionConflict
            );
            q::load(&mut tx, p.user_id(), &r.reference.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!(RevisionConflict))
        }
        .await;
        let retire = view.as_ref().is_ok_and(|view| {
            view.reference.revision > r.reference.revision
                && matches!(view.definition.transport, McpTransport::Stdio { .. })
        });
        self.commit_settings(
            tx,
            p.user_id(),
            retire.then_some((r.reference.id.as_str(), r.reference.revision)),
        )
        .await?;
        Ok(view)
    }

    async fn discover_tools(
        &self,
        caller: &AuthenticatedCaller,
        row: &McpServerView,
    ) -> anyhow::Result<Vec<McpToolSummary>> {
        let principal = caller.principal().user_id();
        let capture = self.capture(principal, row).await?;
        let bindings = secret_bindings(&row.definition.transport);
        let secrets = self.secrets(principal, row, None, &bindings).await?;
        let guard = Guard {
            bindings,
            owner: self.clone(),
            principal: principal.to_owned(),
            reference: row.reference.clone(),
            capture: capture.clone(),
            run: None,
            caller: Some(caller.clone()),
            tool: None,
            authority: None,
        };
        let result = async {
            match &row.definition.transport {
                McpTransport::StreamableHttp { endpoint, .. } => {
                    let client = capture
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("MCP HTTP client is missing."))?;
                    let mut session = Session::connect_captured(
                        client,
                        endpoint,
                        secrets
                            .values()
                            .next()
                            .map(|(_, value)| value)
                            .unwrap_or(""),
                        &guard,
                    )
                    .await?;
                    let listed = session.list_tools().await;
                    drop(session);
                    listed
                }
                McpTransport::Stdio { .. } => {
                    let cwd = self
                        .working_directory(principal, project(&row.definition))
                        .await?;
                    let session = self
                        .stdio
                        .connect(
                            principal,
                            &row.definition,
                            row.reference.revision,
                            &cwd,
                            &secrets
                                .values()
                                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                                .collect::<Vec<_>>(),
                            std::sync::Arc::new(guard.clone()),
                        )
                        .await?;
                    session.list_tools(std::sync::Arc::new(guard.clone())).await
                }
            }
        }
        .await;
        let scrub = Scrubber::load(&self.database)
            .await?
            .combined(&secrets.scrubber());
        let raw = result.map_err(|e| anyhow::anyhow!(scrub.redact_output(&format!("{e:#}"))))?;
        let mut tools = Vec::with_capacity(raw.len());
        for mut tool in raw {
            anyhow::ensure!(
                !scrub.contains(&tool.name)
                    && mask_schema_annotations(&scrub, &mut tool.input_schema),
                "MCP tool identity or schema contains a configured secret."
            );
            let description = scrub.redact_output(&tool.description);
            tools.push(McpToolSummary {
                server_id: row.reference.id.clone(),
                name: tool.name,
                description,
                input_schema: tool.input_schema,
            });
        }
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        q::check_discovery_size(row, &tools)?;
        Ok(tools)
    }
    /// Existing run dispatcher must persist tool intent first and settle failures/unknown; no public raw-call route.
    pub async fn invoke(
        &self,
        run_id: &str,
        chat_id: i64,
        r: &McpRef,
        tool: &str,
        arguments: serde_json::Value,
        policy_revision: i64,
    ) -> anyhow::Result<McpResult> {
        let (_, request, _, _, _) = crate::runs::service::load_execution(&self.database, run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Run missing."))?;
        anyhow::ensure!(
            request.mode != kanto_contracts::runs::AgentRunMode::Plan,
            "Planning mode cannot execute MCP tools."
        );
        crate::policy::access::require_bound(&self.database, &request, run_id, chat_id).await?;
        crate::policy::access::require_effect(
            crate::policy::access::captured(&request)?,
            crate::policy::access::Effect::UnconfinedExternal,
        )?;
        let principal = request
            .execution_principal
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Run authority missing."))?;
        let row = {
            let mut tx = self.database.transaction().await?;
            authority::authorize(
                &mut tx,
                principal,
                request.project_directory_id.as_deref(),
                false,
            )
            .await?;
            let row = q::load(&mut tx, principal, &r.id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("MCP missing."))?;
            tx.commit().await?;
            row
        };
        anyhow::ensure!(
            row.reference == *r
                && row.enabled
                && row.discovery == DiscoveryState::Confirmed
                && row.allowed_tools.iter().any(|t| t == tool),
            "MCP changed, disabled or tool not granted."
        );
        if matches!(row.definition.transport, McpTransport::Stdio { .. }) {
            crate::policy::access::require_effect(
                crate::policy::access::captured(&request)?,
                crate::policy::access::Effect::HostCommand,
            )?;
        }
        // A directory-bound server runs only in that directory. Its secrets are scoped
        // to it, so a run from another directory must not start the server.
        if let Some(bound) = project(&row.definition) {
            anyhow::ensure!(
                request.project_directory_id.as_deref() == Some(bound),
                "This MCP server belongs to another project."
            );
            anyhow::ensure!(
                request.worktree.is_none(),
                "A project-bound MCP server cannot run in an isolated worker checkout."
            );
        }
        let capture = self.capture(principal, &row).await?;
        let bot = if matches!(row.definition.transport, McpTransport::Stdio { .. }) {
            crate::runs::bot_asks::current_bot(&self.database, &request).await?
        } else {
            None
        };
        let bindings = self.bindings_for_bot(principal, &row, bot.as_ref()).await?;
        let secrets = self
            .secrets(
                principal,
                &row,
                bot.as_ref().map(|bot| bot.id.as_str()),
                &bindings,
            )
            .await?;
        let guard = Guard {
            bindings,
            owner: self.clone(),
            principal: principal.to_owned(),
            reference: r.clone(),
            capture: capture.clone(),
            run: Some((run_id.to_owned(), chat_id)),
            caller: None,
            tool: Some((
                tool.to_owned(),
                policy_revision,
                request.project_directory_id.clone(),
            )),
            authority: crate::tools::dispatch::current_effect_authority(),
        };
        let effect = async {
            let response = match &row.definition.transport {
                McpTransport::StreamableHttp { endpoint, .. } => {
                    let client = capture
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("MCP HTTP client is missing."))?;
                    let mut session = Session::connect_captured(
                        client,
                        endpoint,
                        secrets
                            .values()
                            .next()
                            .map(|(_, value)| value)
                            .unwrap_or(""),
                        &guard,
                    )
                    .await?;
                    let called = session.call_tool(tool, &arguments).await;
                    drop(session);
                    called?
                }
                McpTransport::Stdio { .. } => {
                    let cwd =
                        self.run_working_directory(request.project_directory_id.as_deref())?;
                    let session = self
                        .stdio
                        .connect(
                            principal,
                            &row.definition,
                            row.reference.revision,
                            &cwd,
                            &secrets
                                .values()
                                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                                .collect::<Vec<_>>(),
                            std::sync::Arc::new(guard.clone()),
                        )
                        .await?;
                    session
                        .call_tool(tool, &arguments, std::sync::Arc::new(guard.clone()))
                        .await?
                }
            };
            anyhow::ensure!(
                response
                    .get("content")
                    .and_then(|v| v.as_array())
                    .is_some_and(|items| items.len() <= 128)
                    && response.get("isError").is_none_or(|v| v.is_boolean()),
                "MCP returned an invalid tool result; outcome unknown."
            );
            let ok = !response["isError"].as_bool().unwrap_or(false);
            let scrub = Scrubber::load(&self.database)
                .await?
                .combined(&secrets.scrubber());
            scrub.check_json_keys(&response)?;
            let mut output = scrub.redact_output(&super::stringify_mcp_response(response));
            output.truncate(output.floor_char_boundary(output.len().min(96 * 1024)));
            Ok::<_, anyhow::Error>(McpResult { ok, output })
        };
        let errors = Scrubber::load(&self.database)
            .await?
            .combined(&secrets.scrubber());
        tokio::time::timeout(std::time::Duration::from_secs(30), effect)
            .await
            .map_err(|_| anyhow::anyhow!("MCP outcome unknown after timeout; do not replay."))?
            // Model-facing errors. HTTP errors can carry URLs, so only local command output is shown.
            .map_err(|e| {
                if e.is::<RedactionCollision>() {
                    e
                } else if matches!(row.definition.transport, McpTransport::Stdio { .. }) {
                    anyhow::anyhow!(errors.redact_output(&format!("{e:#}")))
                } else {
                    anyhow::anyhow!("MCP operation failed or outcome unknown.")
                }
            })
    }
    fn run_working_directory(
        &self,
        project: Option<&str>,
    ) -> anyhow::Result<super::stdio::WorkingDirectory> {
        #[cfg(unix)]
        {
            let selected = crate::projects::lease::selected_id()?;
            anyhow::ensure!(
                project.is_none() || project == selected.as_deref(),
                "Run project does not match the pinned directory."
            );
            if selected.is_some() {
                crate::projects::lease::with_project(super::stdio::WorkingDirectory::new)
            } else {
                super::stdio::WorkingDirectory::new(&crate::projects::Directory::at(
                    &self.data_dir,
                )?)
            }
        }
        #[cfg(not(unix))]
        anyhow::bail!("Local MCP servers are not available on this system yet.")
    }

    async fn working_directory(
        &self,
        principal: &str,
        project: Option<&str>,
    ) -> anyhow::Result<super::stdio::WorkingDirectory> {
        #[cfg(unix)]
        {
            let Some(project) = project else {
                return super::stdio::WorkingDirectory::new(&crate::projects::Directory::at(
                    &self.data_dir,
                )?);
            };
            let (path, device, inode) = crate::storage::db::queries::projects::workspace_identity(
                &self.database,
                principal,
                project,
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("MCP project is not authorized."))?;
            let directory = crate::projects::Directory::open(&path, &device, &inode)?;
            super::stdio::WorkingDirectory::new(&directory)
        }
        #[cfg(not(unix))]
        anyhow::bail!("Local MCP servers are not available on this system yet.")
    }
    async fn capture(
        &self,
        p: &str,
        row: &McpServerView,
    ) -> anyhow::Result<Option<CapturedHttpClient>> {
        if matches!(row.definition.transport, McpTransport::Stdio { .. }) {
            return Ok(None);
        }
        let capture = NetworkSettings::new(self.database.clone(), self.custody.clone())
            .http_client(
                p,
                project(&row.definition),
                &NetworkTarget {
                    consumer: Some(NetworkScope::Mcp(row.reference.id.clone())),
                    ..Default::default()
                },
                now()?,
            )
            .await?;
        // Mandatory network-owner constructor seam: automatic redirects bypass per-POST authority checks.
        anyhow::ensure!(
            capture.refuses_redirects(),
            "MCP needs a verified no-redirect transport; no request was started."
        );
        Ok(Some(capture))
    }
    async fn bindings_for_bot(
        &self,
        principal: &str,
        row: &McpServerView,
        bot: Option<&kanto_contracts::bots::Bot>,
    ) -> anyhow::Result<Vec<(String, SecretRef)>> {
        let base = secret_bindings(&row.definition.transport);
        if let Some(bot) = bot {
            return NamedSecrets::new(self.database.clone(), self.custody.clone())
                .bot_mcp_bindings(principal, &bot.id, &row.reference.id, &base, now()?)
                .await;
        }
        Ok(base)
    }

    async fn secrets(
        &self,
        p: &str,
        row: &McpServerView,
        bot: Option<&str>,
        bindings: &[(String, SecretRef)],
    ) -> anyhow::Result<SecretEnvironment> {
        Ok(
            NamedSecrets::new(self.database.clone(), self.custody.clone())
                .resolve_environment_for(
                    p,
                    project(&row.definition),
                    bot,
                    SecretConsumerKind::McpEnvironment,
                    &row.reference.id,
                    bindings,
                    now()?,
                )
                .await?,
        )
    }
}
#[derive(Clone)]
struct Guard {
    owner: McpSettings,
    principal: String,
    reference: McpRef,
    capture: Option<CapturedHttpClient>,
    run: Option<(String, i64)>,
    caller: Option<AuthenticatedCaller>,
    bindings: Vec<(String, SecretRef)>,
    tool: Option<(String, i64, Option<String>)>,
    authority: Option<crate::projects::effect::LiveAuthority>,
}
impl DispatchGuard for Guard {
    fn before_dispatch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            if let Some(caller) = &self.caller {
                caller.verify().await?;
            }
            let mut bot = None;
            if let Some((run_id, chat_id)) = &self.run {
                let (_, request, _, _, _) =
                    crate::runs::service::load_execution(&self.owner.database, run_id)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("Run missing."))?;
                crate::policy::access::require_bound(
                    &self.owner.database,
                    &request,
                    run_id,
                    *chat_id,
                )
                .await?;
                crate::policy::access::require_effect(
                    crate::policy::access::captured(&request)?,
                    if self.capture.is_none() {
                        crate::policy::access::Effect::HostCommand
                    } else {
                        crate::policy::access::Effect::UnconfinedExternal
                    },
                )?;
                if self.capture.is_none() {
                    bot =
                        crate::runs::bot_asks::current_bot(&self.owner.database, &request).await?;
                }
            }
            let row = {
                let mut tx = self.owner.database.transaction().await?;
                authority::authorize(&mut tx, &self.principal, None, self.run.is_none()).await?;
                let row = q::load(&mut tx, &self.principal, &self.reference.id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("MCP missing."))?;
                anyhow::ensure!(
                    row.reference == self.reference && row.enabled,
                    "MCP revoked or changed."
                );
                tx.commit().await?;
                row
            };
            if let Some((tool, revision, project)) = &self.tool {
                anyhow::ensure!(
                    row.discovery == DiscoveryState::Confirmed
                        && row.allowed_tools.iter().any(|t| t == tool),
                    "MCP tool revoked or current discovery is unconfirmed."
                );
                crate::policy::settings::ToolPolicies::new(self.owner.database.clone())
                    .require(
                        &self.principal,
                        *revision,
                        &self.reference.tool_policy_key(tool),
                        &crate::policy::settings::MeasuredEffect {
                            project: project.as_deref(),
                            path: None,
                            program: None,
                            host: None,
                            path_confined: false,
                            program_confined: false,
                            network_confined: false,
                        },
                    )
                    .await?;
            }
            anyhow::ensure!(
                self.owner
                    .bindings_for_bot(&self.principal, &row, bot.as_ref())
                    .await?
                    == self.bindings,
                "MCP secret grants changed."
            );
            NamedSecrets::new(self.owner.database.clone(), self.owner.custody.clone())
                .authorize_environment_for(
                    &self.principal,
                    project(&row.definition),
                    bot.as_ref().map(|bot| bot.id.as_str()),
                    SecretConsumerKind::McpEnvironment,
                    &row.reference.id,
                    &self.bindings,
                    now()?,
                )
                .await?;
            if let Some(caller) = &self.caller {
                caller.verify().await?;
            }
            if let Some(authority) = &self.authority {
                authority().await?;
            }
            Ok(())
        })
    }
}
// Only rewrite strings under display keywords at known schema positions. Keys
// in schema maps (such as properties) and data values (such as const) are not annotations.
fn mask_schema_annotations(scrub: &Scrubber, schema: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    if scrub.is_empty() {
        return true;
    }
    let Value::Object(fields) = schema else {
        return !scrub.contains_json(schema);
    };
    fields.iter_mut().all(|(key, value)| {
        if scrub.contains(key) {
            return false;
        }
        match (key.as_str(), value) {
            ("title" | "description", Value::String(text)) => {
                if scrub.contains(text) {
                    *text = scrub.redact_output(text);
                }
                true
            }
            (
                "$defs" | "definitions" | "properties" | "patternProperties" | "dependentSchemas"
                | "dependencies",
                Value::Object(schemas),
            ) => schemas.iter_mut().all(|(name, schema)| {
                !scrub.contains(name) && mask_schema_annotations(scrub, schema)
            }),
            ("allOf" | "anyOf" | "oneOf" | "prefixItems" | "items", Value::Array(schemas)) => {
                schemas
                    .iter_mut()
                    .all(|schema| mask_schema_annotations(scrub, schema))
            }
            (
                "additionalItems"
                | "additionalProperties"
                | "contains"
                | "contentSchema"
                | "else"
                | "if"
                | "items"
                | "not"
                | "propertyNames"
                | "then"
                | "unevaluatedItems"
                | "unevaluatedProperties",
                schema,
            ) => mask_schema_annotations(scrub, schema),
            (_, value) => !scrub.contains_json(value),
        }
    })
}

fn secret_bindings(transport: &McpTransport) -> Vec<(String, SecretRef)> {
    match transport {
        McpTransport::StreamableHttp { bearer, .. } => bearer
            .iter()
            .map(|reference| ("BEARER_TOKEN".to_owned(), reference.clone()))
            .collect(),
        McpTransport::Stdio { environment, .. } => environment
            .iter()
            .map(|binding| (binding.name.clone(), binding.secret.clone()))
            .collect(),
    }
}

async fn authorize_settings(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    project: Option<&str>,
) -> anyhow::Result<()> {
    authority::authorize(tx, principal, project, true)
        .await
        .map_err(settings_authority_error)
}

fn settings_authority_error(error: anyhow::Error) -> anyhow::Error {
    if matches!(
        error.downcast_ref::<authority::Denied>(),
        Some(authority::Denied::Authority)
    ) {
        Failure::Forbidden.into()
    } else {
        error
    }
}

fn now() -> anyhow::Result<i64> {
    Ok(i64::try_from(crate::storage::unix_timestamp()?)?)
}
fn project(d: &McpDefinition) -> Option<&str> {
    match &d.transport {
        McpTransport::Stdio { project_id, .. } => {
            (!project_id.is_empty()).then_some(project_id.as_str())
        }
        _ => None,
    }
}
pub(crate) fn valid_server_id(id: &str) -> bool {
    crate::policy::settings::safe_id(id) && !id.contains(':')
}

pub fn validate(d: &McpDefinition) -> anyhow::Result<()> {
    anyhow::ensure!(
        valid_server_id(&d.id) && !d.label.trim().is_empty() && d.label.len() <= 256,
        "Invalid MCP identity; server IDs cannot contain colons."
    );
    match &d.transport {
        McpTransport::StreamableHttp { endpoint, bearer } => {
            let url =
                reqwest::Url::parse(endpoint).map_err(|_| anyhow::anyhow!("Invalid MCP URL."))?;
            anyhow::ensure!(
                url.scheme() == "https"
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "MCP needs HTTPS without embedded credentials/query/fragment."
            );
            if let Some(r) = bearer {
                anyhow::ensure!(
                    crate::policy::settings::safe_id(&r.id) && r.revision > 0,
                    "Invalid MCP secret reference."
                );
            }
        }
        McpTransport::Stdio {
            executable,
            arguments,
            project_id,
            environment,
        } => {
            anyhow::ensure!(
                !executable.is_empty()
                    && executable.len() <= 4096
                    && !executable.contains('\0')
                    && arguments.len() <= 64
                    && arguments
                        .iter()
                        .all(|a| a.len() <= 4096 && !a.contains('\0'))
                    && (project_id.is_empty() || crate::policy::settings::safe_id(project_id))
                    && environment.len() <= 32,
                "Invalid stdio definition."
            );
            anyhow::ensure!(arguments.iter().all(|a|{let a=a.to_ascii_lowercase();!["--token","--api-key","--apikey","--password","--secret","--authorization","bearer ","authorization:","api_key="].iter().any(|key|a.contains(key))}),"Inline credential arguments are unsupported; use exact named environment references.");
            let mut names = std::collections::BTreeSet::new();
            for b in environment {
                anyhow::ensure!(
                    kanto_contracts::secrets::valid_environment_slot(&b.name)
                        && names.insert(&b.name)
                        && crate::policy::settings::safe_id(&b.secret.id)
                        && b.secret.revision > 0,
                    "Invalid environment reference."
                );
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn isolated_stdio_calls_write_only_in_the_accepted_checkout() {
        use std::sync::Arc;
        struct Allowed;
        impl DispatchGuard for Allowed {
            fn before_dispatch(&self) -> futures_util::future::BoxFuture<'_, anyhow::Result<()>> {
                Box::pin(async { Ok(()) })
            }
        }
        let f = crate::storage::db::test_support::Fixture::sqlite().await;
        crate::storage::db::test_support::seed_user(&f.database, "owner").await;
        let project = f.root.join("project");
        let checkout = project.join(".worktree/worker");
        std::fs::create_dir_all(&checkout).unwrap();
        let principal = Principal::verified("owner".into(), "admin".into());
        let registered = crate::projects::Projects::new(f.database.clone())
            .register(&principal, project.to_str().unwrap())
            .await
            .unwrap();
        let pool = Arc::new(super::super::stdio::Pool::default());
        let settings = McpSettings::new(
            f.database.clone(),
            CredentialCustody::open(&f.root, Arc::new(tokio::sync::Mutex::new(()))).unwrap(),
            pool.clone(),
            f.root.clone(),
        );
        let tree = crate::runs::children::worktree::WorkerWorktree {
            path: ".worktree/worker".into(),
            branch: "worker".into(),
            base: "base".into(),
            owner: "run".into(),
            directory_identity: None,
        };
        let directory = crate::projects::Projects::new(f.database.clone())
            .open_frozen("owner", &registered.id)
            .await
            .unwrap();
        let isolated = directory.subdirectory(&tree.path, false).unwrap();
        let cwd = crate::projects::lease::scope(
            Some((registered.id.clone(), Arc::new(isolated))),
            async { settings.run_working_directory(Some(&registered.id)) },
        )
        .await
        .unwrap();
        // A pathname replacement after verification must not redirect the spawn.
        let original = project.join(".worktree/original");
        std::fs::rename(&checkout, &original).unwrap();
        std::fs::create_dir(&checkout).unwrap();
        let script = f.root.join("writer.py");
        std::fs::write(
            &script,
            r#"import sys,json,pathlib
for line in sys.stdin:
 r=json.loads(line)
 if 'id' not in r: continue
 if r['method']=='initialize': result={'protocolVersion':'2025-03-26','capabilities':{'tools':{}},'serverInfo':{'name':'fixture','version':'1'}}
 else:
  pathlib.Path('written.txt').write_text('worker only')
  result={'content':[]}
 print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}),flush=True)
"#,
        )
        .unwrap();
        let definition = McpDefinition {
            id: "writer".into(),
            label: "Writer".into(),
            transport: McpTransport::Stdio {
                executable: "python3".into(),
                arguments: vec![script.display().to_string()],
                project_id: String::new(),
                environment: vec![],
            },
        };
        let session = pool
            .connect("owner", &definition, 1, &cwd, &[], Arc::new(Allowed))
            .await
            .unwrap();
        session
            .call_tool("write", &serde_json::json!({}), Arc::new(Allowed))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(original.join("written.txt")).unwrap(),
            "worker only"
        );
        assert!(!project.join("written.txt").exists());
        assert!(!checkout.join("written.txt").exists());
        let mut invalid = tree;
        invalid.path = "../outside".into();
        assert!(directory.subdirectory(&invalid.path, false).is_err());
        pool.shutdown().await;
    }

    #[test]
    fn ambiguous_server_component_is_rejected_before_it_can_break_admission() {
        let mut definition = McpDefinition {
            id: "a:b".into(),
            label: "MCP".into(),
            transport: McpTransport::StreamableHttp {
                endpoint: "https://example.test/mcp".into(),
                bearer: None,
            },
        };
        assert!(validate(&definition)
            .unwrap_err()
            .to_string()
            .contains("colons"));
        definition.id = "a".into();
        assert!(validate(&definition).is_ok());
    }

    #[test]
    fn inline_secrets_stdio_credential_arguments_and_tls_downgrade_are_rejected() {
        for endpoint in [
            "http://example.test/mcp",
            "https://user:secret@example.test/mcp",
            "https://example.test/mcp?token=secret",
        ] {
            assert!(validate(&McpDefinition {
                id: "m".into(),
                label: "MCP".into(),
                transport: McpTransport::StreamableHttp {
                    endpoint: endpoint.into(),
                    bearer: None
                }
            })
            .is_err());
        }
        assert!(validate(&McpDefinition {
            id: "m".into(),
            label: "MCP".into(),
            transport: McpTransport::Stdio {
                executable: "mcp-server".into(),
                arguments: vec!["--token=not-a-reference".into()],
                project_id: "project".into(),
                environment: vec![]
            }
        })
        .is_err());
    }
}
