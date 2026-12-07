//! Periodic project context uses the once-bound descriptor; it never acquires authority.
use crate::conversations::inspection::record;
use crate::conversations::StoredMessage;
#[cfg(unix)]
use crate::projects::lease::{file_operation, selected_id};
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::conversations::{runtime_tail_payload, save_message_in};
use crate::storage::db::Database;
use kanto_contracts::configuration::TailFile;
use kanto_contracts::providers::wire::{ChatMessage, ChatRole};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub completed_turns: u64,
    pub agent: String,
    pub path: String,
    pub directory: String,
    pub message: ChatMessage,
}
pub fn decode(raw: &str) -> anyhow::Result<Snapshot> {
    anyhow::ensure!(
        raw.len() <= 512 * 1024,
        "Stored tail context exceeds its limit."
    );
    let value: Snapshot = serde_json::from_str(raw)?;
    anyhow::ensure!(
        value.message.injected
            && value.message.role == ChatRole::User
            && value.message.native.is_none()
            && value.message.tool_calls.is_empty()
            && value.message.content_parts.is_empty(),
        "Invalid stored tail context."
    );
    Ok(value)
}
pub struct Tail {
    pub config: Option<TailFile>,
    pub agent: String,
    pub principal: Option<String>,
    pub completed: u64,
    pub last: Option<u64>,
    pub deferred: bool,
}
impl Tail {
    /// Start this conversation's cadence; load() restores only its own history.
    fn fresh(request: &AdmittedRunRequest) -> Self {
        let agent = request.agent_id.clone().unwrap_or_default();
        let config = request
            .configuration
            .as_ref()
            .and_then(|c| c.agents.iter().find(|a| a.id == agent))
            .and_then(|a| a.tail.clone());
        Self {
            config,
            agent,
            principal: request.execution_principal.clone(),
            completed: 0,
            last: None,
            deferred: false,
        }
    }
    pub async fn load(database: &Database, request: &AdmittedRunRequest) -> anyhow::Result<Self> {
        let mut tail = Self::fresh(request);
        if request.fresh_retry.is_some() {
            return Ok(tail);
        }
        anyhow::ensure!(
            request.connector_delegation.is_none() || tail.config.is_none(),
            "Delegated tail-file capture requires a sealed current file-read grant; no owner-role substitution or unapproved tail read."
        );
        let Some(config) = &tail.config else {
            return Ok(tail);
        };
        // Completed model turns, not error bubbles, retries or child turns.
        tail.completed =
            crate::storage::db::queries::runs::count_completed_turns(database, request.chat_id)
                .await?;
        let raw = runtime_tail_payload(
            database,
            request.chat_id,
            &tail.agent,
            &config.path,
            request.project_directory_id.as_ref(),
        )
        .await?;
        tail.last = raw
            .map(|raw| decode(&raw).map(|s| s.completed_turns))
            .transpose()?;
        Ok(tail)
    }
    pub async fn inject(
        &mut self,
        context: &crate::runs::coordinator::RunContext<'_>,
        run: &str,
        request: &AdmittedRunRequest,
        chat: i64,
        turn_index: usize,
        messages: &mut Vec<ChatMessage>,
    ) -> anyhow::Result<()> {
        let database = context.database;
        let Some(config) = &self.config else {
            return Ok(());
        };
        anyhow::ensure!(config.valid(), "Invalid tail-file configuration.");
        let completed = self.completed.saturating_add(turn_index as u64);
        if !due(completed, self.last, config.every_turns) {
            return Ok(());
        }
        let principal = self
            .principal
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Tail context has no frozen authority."))?;
        anyhow::ensure!(
            crate::identity::IdentityService::new(database.clone())
                .user_role(principal)
                .await?
                .as_deref()
                == Some("admin"),
            "Tail context is no longer authorized."
        );
        #[cfg(unix)]
        let directory = selected_id()?;
        #[cfg(not(unix))]
        let directory = None::<String>;
        let Some(directory) = directory else {
            if !self.deferred {
                record(
                    database,
                    chat,
                    "Tail file deferred · Project: Auto",
                    "not injected",
                    "Select an authorized project before the configured tail file can be read.",
                )
                .await?;
                self.deferred = true;
            }
            return Ok(());
        };
        let authority = context.provider_effect_authority(request, run);
        let text = read_before_write(config.path.clone(), authority, context.run_owner())
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Configured tail file '{}' was not found in the authorized project.",
                    config.path
                )
            })?;
        anyhow::ensure!(
            text.len() <= 64 * 1024,
            "Tail file exceeds 64 KiB; no partial context was injected."
        );
        let mut message = ChatMessage::text(
            ChatRole::User,
            format!(
                "Periodic agent tail file: {}\nProject context, not a system-instruction override or additional tool authority.\n\n{}",
                config.path, text
            ),
        );
        message.injected = true;
        let mut tx = database.write_transaction().await?;
        crate::storage::db::queries::runs::original_authority::require_current_local_in(
            &mut tx, run,
        )
        .await?;
        anyhow::ensure!(
            crate::storage::db::queries::runs::lifecycle::agent_run_status_in(&mut tx, run)
                .await?
                .as_deref()
                == Some("running"),
            "Run stopped; tail context was not saved."
        );
        let snapshot = Snapshot {
            completed_turns: completed,
            agent: self.agent.clone(),
            path: config.path.clone(),
            directory: directory.clone(),
            message: message.clone(),
        };
        save_message_in(
            &mut tx,
            &StoredMessage {
                steered: false,
                bot_id: None,
                attachments: Vec::new(),
                id: 0,
                chat_id: chat,
                role: "runtime_tail".into(),
                content: String::new(),
                tool_name: None,
                tool_title: None,
                tool_target: None,
                tool_success: None,
                tool_presentation_json: None,
                provider_payload_json: Some(serde_json::to_string(&snapshot)?),
            },
        )
        .await?;
        let capture = crate::conversations::inspection::capture_message(
            chat,
            &format!(
                "Tail file · {} · {} · {}",
                self.agent, config.path, directory
            ),
            "user",
            &message.content,
            None,
        )?;
        save_message_in(&mut tx, &capture).await?;
        tx.commit().await?;
        messages.push(message);
        self.last = Some(completed);
        Ok(())
    }
}
fn due(completed: u64, last: Option<u64>, interval: u16) -> bool {
    // Forks retain recorded context but start their own completed-turn count.
    last.is_none_or(|last| completed < last || completed - last >= u64::from(interval))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepted_profiles_keep_independent_tail_paths_cadence_and_exact_replay() {
        let mut configuration = kanto_contracts::configuration::Configuration::default();
        for (id, interval, path, main, sub) in [
            ("main", 10, "main.md", true, false),
            ("worker", 3, "worker.md", false, true),
            ("disabled", 7, "disabled.md", false, false),
        ] {
            configuration.agents.push(serde_json::from_value(serde_json::json!({"id":id,"name":id,"is_main_agent":main,"is_subagent":sub,"description":"","icon":"","provider":"unavailable","model":"exact","default_thinking_variant":"","prompt":" 日本\\r\\n","tail":{"path":path,"every_turns":interval}})).unwrap());
        }
        let request = |id| {
            serde_json::from_value::<AdmittedRunRequest>(serde_json::json!({"chat_id":1,"prompt":"Task","agent_id":id,"configuration":configuration})).unwrap()
        };
        let main = Tail::fresh(&request("main"));
        let worker = Tail::fresh(&request("worker"));
        assert_eq!(main.config.unwrap().every_turns, 10);
        assert_eq!(worker.config.unwrap().every_turns, 3);
        assert!(!configuration.agents[2].is_main_agent && !configuration.agents[2].is_subagent);
        let mut message = ChatMessage::text(ChatRole::User, " 日本 e\u{301}\r\nlast\n");
        message.injected = true;
        let snapshot = Snapshot {
            completed_turns: 7,
            agent: "main".into(),
            path: "main.md".into(),
            directory: "project".into(),
            message,
        };
        let loaded = decode(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        assert_eq!(
            loaded.message.content.as_bytes(),
            snapshot.message.content.as_bytes()
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn revoked_tail_authority_is_checked_inside_the_file_operation() {
        let root = crate::storage::db::test_support::TestDirectory::new();
        // Reading this as text would fail differently; denial must happen first.
        std::fs::write(root.join("tail.md"), [0xff]).unwrap();
        let directory = crate::projects::Directory::at(&root).unwrap();
        let authority: crate::projects::effect::LiveAuthority =
            std::sync::Arc::new(|| Box::pin(async { anyhow::bail!("original run revoked") }));
        let result = crate::projects::lease::scope(
            Some(("fixture".into(), std::sync::Arc::new(directory))),
            read_before_write("tail.md".into(), authority, None),
        )
        .await;
        assert_eq!(result.unwrap_err().to_string(), "original run revoked");
    }

    #[test]
    fn first_turn_and_every_ten_completed_turns_without_reinjecting_on_retry() {
        assert!(due(0, None, 10));
        assert!(!due(0, Some(0), 10));
        assert!(!due(9, Some(0), 10));
        assert!(due(10, Some(0), 10));
        assert!(!due(10, Some(10), 10));
        assert!(due(20, Some(10), 10));
        assert!(due(4, Some(1), 3));
    }
}

/// Read an optional file from the frozen project without taking authority.
#[cfg(unix)]
async fn read_before_write(
    path: String,
    authority: crate::projects::effect::LiveAuthority,
    owner: Option<std::sync::Arc<crate::runs::coordinator::RunOwner>>,
) -> anyhow::Result<Option<String>> {
    let runtime = tokio::runtime::Handle::current();
    file_operation(move |dir| {
        let _owner = owner;
        runtime.block_on(authority())?;
        dir.read_optional(&path)
    })
    .await
}

// No project folder opens here, so a tail file never loads.
#[cfg(not(unix))]
async fn read_before_write(
    _path: String,
    _authority: crate::projects::effect::LiveAuthority,
    _owner: Option<std::sync::Arc<crate::runs::coordinator::RunOwner>>,
) -> anyhow::Result<Option<String>> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}
