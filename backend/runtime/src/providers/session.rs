//! Provider-owned sessions. Kanto retains run/effect ownership; this contract
//! keeps controls independent of the event reader and never exposes replay to clients.
pub(crate) mod tools;

use crate::providers::{Model, ModelProtocol, ProviderAdapter, ProviderFuture};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, oneshot};

/// Only canonical UUID-named private session directories belong to this owner.
pub(crate) fn private_data_id(name: &str) -> Option<uuid::Uuid> {
    let id = uuid::Uuid::parse_str(name).ok()?;
    (id.to_string() == name).then_some(id)
}

pub(crate) async fn remove_private_data(data_dir: &Path, id: uuid::Uuid) -> anyhow::Result<()> {
    let path = data_dir.join("provider-session-data").join(id.to_string());
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Called before execution starts, so no new session can race orphan discovery.
pub async fn remove_orphan_data(
    database: &crate::storage::db::Database,
    data_dir: &Path,
) -> anyhow::Result<()> {
    let mut dirs = match tokio::fs::read_dir(data_dir.join("provider-session-data")).await {
        Ok(dirs) => dirs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let live = crate::storage::db::queries::runs::provider_sessions::all_sessions(database)
        .await?
        .into_iter()
        .collect::<HashSet<_>>();
    while let Some(dir) = dirs.next_entry().await? {
        let name = dir.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(id) = private_data_id(name) {
            if !live.contains(name) && dir.file_type().await?.is_dir() {
                remove_private_data(data_dir, id).await?;
            }
        }
    }
    Ok(())
}

pub trait SessionProvider: Sync {
    fn protocol(&self) -> ModelProtocol;
    fn runtime_compatibility(&self) -> &'static str;
    fn open<'a>(&'a self, request: SessionOpen) -> ProviderFuture<'a, OpenedSession>;
}

/// Backend-only, deliberately neither Debug nor Serialize. The key is resolved
/// through the installation's existing credential custody before open.
pub struct SessionOpen {
    pub model: String,
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    pub system_prompt: String,
    pub session_id: String,
    pub resume: bool,
    pub credential: String,
    pub max_turns: Option<u32>,
    pub endpoint: String,
    pub token: String,
    /// Bare names of the Kanto tools this run offers on its MCP route. The
    /// provider admits exactly these under its own tool prefix, and no others.
    pub tools: Vec<String>,
    /// Effort level for providers that accept one; None keeps the provider default.
    pub effort: Option<String>,
    pub environment: Vec<(&'static str, String)>,
    pub helper_root: PathBuf,
    /// Retain the physical owner until the helper process group is joined.
    pub(crate) physical_owner: std::sync::Arc<dyn Send + Sync>,
    pub(crate) lifecycle: std::sync::Arc<crate::resources::RuntimeLifecycle>,
    pub(crate) run_id: String,
}

pub struct OpenedSession {
    pub control: SessionControl,
    pub(crate) events: mpsc::Receiver<(
        anyhow::Result<SessionEvent>,
        tokio::sync::OwnedSemaphorePermit,
    )>,
}

impl OpenedSession {
    pub async fn next_event(&mut self) -> Option<anyhow::Result<SessionEvent>> {
        self.events.recv().await.map(|(event, _)| event)
    }
}

#[derive(Clone)]
pub struct SessionControl(pub(crate) mpsc::Sender<Command>);
pub(crate) enum Command {
    Send(Value, oneshot::Sender<anyhow::Result<()>>),
    Interrupt(oneshot::Sender<anyhow::Result<()>>),
    Close(oneshot::Sender<anyhow::Result<()>>),
}
impl SessionControl {
    async fn request(
        &self,
        command: impl FnOnce(oneshot::Sender<anyhow::Result<()>>) -> Command,
    ) -> anyhow::Result<()> {
        let (tx, rx) = oneshot::channel();
        self.0.send(command(tx)).await.map_err(|_| {
            anyhow::anyhow!("Provider session control ended; delivery may be unknown.")
        })?;
        rx.await.map_err(|_| {
            anyhow::anyhow!("Provider session control ended; delivery may be unknown.")
        })?
    }
    pub async fn send(&self, content: Value) -> anyhow::Result<()> {
        self.request(|reply| Command::Send(content, reply)).await
    }
    pub async fn interrupt(&self) -> anyhow::Result<()> {
        self.request(Command::Interrupt).await
    }
    pub async fn close(&self) -> anyhow::Result<()> {
        self.request(Command::Close).await
    }
}

pub enum SessionEvent {
    Initialized,
    Text(String),
    Reasoning(String),
    MessageCompleted,
    MessageStarted,
    /// Safe metadata only. SDK IDs and raw envelopes stay inside the adapter.
    Compaction {
        input_tokens: Option<u64>,
    },
    Completed(SessionCompletion),
}
pub struct SessionCompletion {
    pub success: bool,
    pub code: String,
    pub turns: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// SDK-estimated API cost, never a provider bill or subscription charge.
    pub estimated_cost_usd: Option<f64>,
}

pub fn capability<'a>(
    adapter: &'a dyn ProviderAdapter,
    model: &Model,
) -> anyhow::Result<Option<&'a dyn SessionProvider>> {
    let session = adapter.session_provider();
    anyhow::ensure!(
        match session {
            Some(provider) => model.protocol == provider.protocol() && model.protocol == ModelProtocol::ClaudeAgentSdk,
            None => model.protocol != ModelProtocol::ClaudeAgentSdk,
        },
        "Provider session capability and the captured model protocol disagree. Refresh this account's catalog and select the model again."
    );
    Ok(session)
}
pub fn require_http(adapter: &dyn ProviderAdapter, model: &Model) -> anyhow::Result<()> {
    anyhow::ensure!(
        capability(adapter, model)?.is_none(),
        "This model requires a Kanto provider session; direct HTTP inference is unsupported."
    );
    Ok(())
}

pub(crate) struct NoHttpParser;
impl crate::providers::ProviderStreamParser for NoHttpParser {
    fn push(&mut self, _chunk: &str) -> anyhow::Result<Vec<crate::providers::ChatStreamEvent>> {
        anyhow::bail!("Session provider cannot parse HTTP inference.")
    }
    fn finish(&mut self) -> anyhow::Result<Vec<crate::providers::ChatStreamEvent>> {
        anyhow::bail!("Session provider cannot parse HTTP inference.")
    }
}
