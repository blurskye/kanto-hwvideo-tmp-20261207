//! Durable bot asks. Commit signals wake the live run; recovery closes its unanswered asks.
use crate::{
    resources::{RuntimeHandles, RuntimeResources},
    runs::context::AdmittedRunRequest,
    storage::db::{
        queries::runs::{bot_asks as q, lifecycle, observation},
        Database,
    },
};
use kanto_contracts::{
    bots::{Bot, BotAsk, BotAskAnswer, BotScope},
    providers::wire::ToolCall,
};
use std::fmt::Write as _;

pub(crate) const DENIED: &str = "The user didn't allow this, so it didn't run.";
const COMMAND_PREVIEW_CHARS: usize = 4096;

pub(crate) async fn current_bot(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<Option<Bot>> {
    if request.connector_delegation.is_some() {
        return Ok(None);
    }
    let Some(bot) = request.bot_id.as_deref() else {
        return Ok(None);
    };
    let principal = request
        .execution_principal
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Bot does not belong to this account."))?;
    crate::storage::db::queries::bots::by_id(database, principal, bot)
        .await?
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("This chat's bot no longer exists."))
}

pub(crate) async fn bot_tool_scopes(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
    call: &ToolCall,
) -> anyhow::Result<Vec<BotScope>> {
    use crate::policy::access::{call_effect, Effect};
    let effect = call_effect(call);
    // The isolated desktop includes a terminal, so native GUI input cannot
    // sidestep this bot's Ask first for commands.
    let desktop_input = call.name == "desktop"
        && matches!(
            call.arguments["kind"].as_str(),
            Some("click" | "type" | "press")
        );
    if !desktop_input && !matches!(effect, Effect::ScopedFileEdit | Effect::SandboxedCommand) {
        return Ok(Vec::new());
    }
    let Some(bot) = current_bot(database, request).await? else {
        return Ok(Vec::new());
    };
    let principal = request
        .execution_principal()
        .ok_or_else(|| anyhow::anyhow!("Missing run principal."))?;
    let approval = crate::policy::settings::ToolPolicies::new(database.clone())
        .approval(
            principal,
            request.project_directory_id(),
            request.tool_policy_revision.unwrap_or(0),
            &call.name,
        )
        .await?;
    if approval == kanto_contracts::tools::policy::ToolApproval::AlwaysAllow {
        return Ok(Vec::new());
    }
    let mut asks = Vec::new();
    if (effect == Effect::SandboxedCommand || desktop_input)
        && bot.ask_first.contains(&BotScope::Commands)
    {
        asks.push(BotScope::Commands);
    }
    Ok(asks)
}

/// The effect owner rechecks the exact call's grants just before starting.
pub(crate) async fn require_bot(
    database: &Database,
    run: &str,
    request: &crate::runs::context::AdmittedRunRequest,
    call: &ToolCall,
) -> anyhow::Result<()> {
    let scopes = bot_tool_scopes(database, request, call).await?;
    if !scopes.is_empty() {
        let mut tx = database.transaction().await?;
        for scope in &scopes {
            anyhow::ensure!(
                q::find_in(&mut tx, run, Some(&call.id), scope)
                    .await?
                    .and_then(|ask| ask.answer)
                    == Some(BotAskAnswer::Allowed),
                DENIED
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn ask(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: Option<&str>,
    scope: BotScope,
    action: String,
    command: Option<(String, bool)>,
) -> anyhow::Result<BotAskAnswer> {
    let bot = request
        .bot_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Bot not found."))?;
    let _pause = crate::codemode::pause_for_question();
    // Subscribe before the write/read so even an immediate answer cannot be missed.
    let mut changes = database.signals().subscribe();
    'ask: loop {
        let mut tx = database.write_transaction().await?;
        if handles.engine_intake_closed(run) {
            return Ok(BotAskAnswer::Stopped);
        }
        let ask = if let Some(ask) = q::find_in(&mut tx, run, call, &scope).await? {
            // Secret decisions apply to the run. A command or project decision
            // must never authorize another tool invocation with the same ID.
            anyhow::ensure!(
                call.is_none() || matches!(&scope, BotScope::Secret(_)),
                "This bot tool call ID already requested approval."
            );
            ask
        } else if let Some(ask) = match &scope {
            // One open request per bot and project: another run waits on the
            // same one, and a run you already said no to isn't asked again.
            BotScope::Project(_) => q::standing_in(&mut tx, run, bot, &scope).await?,
            _ => None,
        } {
            ask
        } else {
            let (command, truncated) = command.clone().unzip();
            let ask = BotAsk {
                id: crate::runs::service::new_run_id(),
                run_id: run.into(),
                bot_id: bot.into(),
                chat_id: request.chat_id,
                call_id: call.map(str::to_owned),
                scope: scope.clone(),
                action: action.clone(),
                command,
                command_truncated: Some(truncated.unwrap_or(false)),
                created_at: crate::storage::unix_timestamp()? as i64,
                answer: None,
            };
            q::insert_in(&mut tx, &ask).await?;
            ask
        };
        tx.commit().await?;
        // Only this run's own request is closed when this run stops waiting.
        let own = ask.run_id == run;
        let deadlines = crate::codemode::script_deadlines();
        loop {
            let mut tx = database.transaction().await?;
            let answer = q::load_in(&mut tx, &ask.id).await?.and_then(|a| a.answer);
            let running = lifecycle::running_in(&mut tx, run).await?;
            tx.commit().await?;
            if !running {
                q::stop_run(database, run).await?;
                return Ok(BotAskAnswer::Stopped);
            }
            if let Some(answer) = answer {
                // Another run's request closed unanswered: this run asks itself.
                if answer == BotAskAnswer::Stopped && !own {
                    continue 'ask;
                }
                return Ok(answer);
            }
            tokio::select! {
                _ = changes.recv() => {},
                _ = handles.wait_for_engine_intake_close(run) => {
                    q::stop_run(database, run).await?;
                    return Ok(BotAskAnswer::Stopped);
                }
                _ = crate::codemode::wait_for_question_close(&deadlines) => {
                    if own {
                        let mut tx = database.write_transaction().await?;
                        if let Some(mut pending) = q::load_in(&mut tx, &ask.id).await? {
                            q::finish_in(&mut tx, &mut pending, BotAskAnswer::Stopped).await?;
                        }
                        tx.commit().await?;
                    }
                    return Ok(BotAskAnswer::Stopped);
                }
                _ = handles.lifecycle.wait_for_stop() => {
                    q::stop_run(database, run).await?;
                    return Ok(BotAskAnswer::Stopped);
                }
                _ = crate::codemode::wait_for_script_end() => {
                    if own {
                        let mut tx = database.write_transaction().await?;
                        if let Some(mut pending) = q::load_in(&mut tx, &ask.id).await? {
                            q::finish_in(&mut tx, &mut pending, BotAskAnswer::Stopped).await?;
                        }
                        tx.commit().await?;
                    }
                    return Ok(BotAskAnswer::Stopped);
                }
            }
        }
    }
}

pub(crate) async fn before_tool(
    database: &Database,
    handles: &RuntimeHandles,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
) -> anyhow::Result<()> {
    let scopes = bot_tool_scopes(database, request, call).await?;
    if scopes.is_empty() {
        return Ok(());
    }
    let (action, preview) = if call.name == "command_run" {
        (
            "run a command",
            Some((
                command_preview(database, credentials, request, call).await?,
                false,
            )),
        )
    } else if call.name == "desktop" {
        ("send input to its desktop", None)
    } else {
        (
            "change project files",
            file_preview(database, credentials, request, call).await,
        )
    };
    for scope in scopes {
        anyhow::ensure!(
            ask(
                database,
                handles,
                request,
                run,
                Some(&call.id),
                scope,
                action.into(),
                preview.clone()
            )
            .await?
                == BotAskAnswer::Allowed,
            DENIED
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn command_preview(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    call: &ToolCall,
) -> anyhow::Result<String> {
    let command = crate::tools::project::parse_run_command(&call.arguments)?;
    command_text(database, credentials, request, command.request()).await
}

/// No command tool is offered here, so no bot can be asked about one.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn command_preview(
    _database: &Database,
    _credentials: &crate::credentials::CredentialCustody,
    _request: &AdmittedRunRequest,
    _call: &ToolCall,
) -> anyhow::Result<String> {
    anyhow::bail!("Commands are not available on this system yet.")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn command_text(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    command: &kanto_contracts::tools::project::RunCommand,
) -> anyhow::Result<String> {
    let redaction = crate::credentials::scrub::Scrubber::load(database).await?;
    let text = redaction.redact_named_output(&command.command);
    anyhow::ensure!(
        text.len() <= crate::execution::command::COMMAND_BYTES_LIMIT,
        "The full command cannot be shown safely. No command started."
    );
    Ok(text)
}

// File asks use the same stored preview as command asks, but send only the
// operations and paths, never write contents or patch hunks.
async fn file_preview(
    database: &Database,
    credentials: &crate::credentials::CredentialCustody,
    request: &AdmittedRunRequest,
    call: &kanto_contracts::providers::wire::ToolCall,
) -> Option<(String, bool)> {
    use crate::projects::edits::patch::{self, PatchOp};

    let redaction = crate::credentials::scrub::Scrubber::load(database)
        .await
        .ok()?;
    let path = |value: &str| format!("{:?}", redaction.redact_named_output(value));
    let mut preview = String::new();
    match call.name.as_str() {
        "file_write" => {
            let file = call.arguments.get("path")?.as_str()?;
            write!(preview, "Write {}", path(file)).expect("writing to a string");
        }
        "file_patch" => {
            let ops = patch::parse(call.arguments.get("patch")?.as_str()?).ok()?;
            for op in ops {
                match op {
                    PatchOp::Add { path: file, .. } => writeln!(preview, "Write {}", path(&file)),
                    PatchOp::Delete { path: file } => writeln!(preview, "Delete {}", path(&file)),
                    PatchOp::Update {
                        path: file,
                        move_to: Some(to),
                        ..
                    } => writeln!(preview, "Patch and move {} to {}", path(&file), path(&to)),
                    PatchOp::Update { path: file, .. } => {
                        writeln!(preview, "Patch {}", path(&file))
                    }
                }
                .expect("writing to a string");
            }
        }
        _ => return None,
    }
    Some(bounded_preview(preview.trim_end()))
}

fn bounded_preview(redacted: &str) -> (String, bool) {
    let mut chars = redacted.chars();
    let preview = chars.by_ref().take(COMMAND_PREVIEW_CHARS).collect();
    (preview, chars.next().is_some())
}

#[cfg(test)]
#[test]
fn preview_marks_only_commands_that_were_cut() {
    let exact = "é".repeat(COMMAND_PREVIEW_CHARS);
    assert_eq!(bounded_preview(&exact), (exact.clone(), false));
    assert_eq!(bounded_preview(&format!("{exact}!")), (exact, true));
}

#[derive(Debug)]
pub struct AnswerConflict;

impl std::fmt::Display for AnswerConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This request was already answered.")
    }
}

impl std::error::Error for AnswerConflict {}

pub async fn answer(
    resources: &RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    id: &str,
    allow: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Couldn't answer the request. Try again."
    );
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    settle_in(&mut tx, caller.principal().user_id(), id, allow).await?;
    tx.commit().await
}

/// One answer in the caller's transaction. Allow on a project request saves
/// the copy grant in the same write, so the waiting run reads both at once.
pub(crate) async fn settle_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &str,
    id: &str,
    allow: bool,
) -> anyhow::Result<()> {
    let refused = || anyhow::anyhow!("Couldn't answer the request. Try again.");
    let mut ask = q::load_in(tx, id).await?.ok_or_else(refused)?;
    anyhow::ensure!(
        observation::scoped_state_in(tx, principal, &ask.run_id)
            .await?
            .is_some(),
        refused()
    );
    let decision = if allow {
        BotAskAnswer::Allowed
    } else {
        BotAskAnswer::DeniedByYou
    };
    match ask.answer {
        Some(answer) if answer != decision => return Err(AnswerConflict.into()),
        Some(_) => {}
        None => {
            anyhow::ensure!(
                crate::storage::db::queries::runs::lifecycle::running_in(tx, &ask.run_id).await?,
                refused()
            );
            if let (true, BotScope::Project(project)) = (allow, &ask.scope) {
                crate::storage::db::queries::bots::grant_project_in(
                    tx,
                    principal,
                    &ask.bot_id,
                    project,
                )
                .await?;
            }
            q::finish_in(tx, &mut ask, decision).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scheduled_approval_does_not_authorize_an_interactive_call() {
        use crate::storage::db::{queries, test_support::execute};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        execute(
            &db,
            "insert into users values('owner','owner','admin',true,1,1)",
        )
        .await
        .unwrap();
        execute(
            &db,
            r#"insert into bots(id,principal_id,name,icon,agent_id,created_at,ask_first)
            values('bot','owner','Bot','','lead',1,'["commands"]')"#,
        )
        .await
        .unwrap();
        for run in ["scheduled", "interactive"] {
            queries::attention::fixture::run(&db, run, 1, "owner", "running", None, 1).await;
        }
        execute(
            &db,
            "update agent_runs set request_json=json_set(request_json,'$.bot_id','bot')",
        )
        .await
        .unwrap();
        let request = serde_json::from_value(serde_json::json!({
            "chat_id": 1, "bot_id": "bot", "prompt": "Work", "execution_principal": "owner",
        }))
        .unwrap();
        let call = ToolCall {
            id: "same-call".into(),
            name: "command_run".into(),
            arguments: serde_json::json!({"command":"git status"}),
        };
        let mut ask = BotAsk {
            id: "scheduled-ask".into(),
            run_id: "scheduled".into(),
            bot_id: "bot".into(),
            chat_id: 1,
            call_id: Some(call.id.clone()),
            scope: BotScope::Commands,
            action: "run a command".into(),
            command: None,
            command_truncated: Some(false),
            created_at: 1,
            answer: None,
        };
        let mut tx = db.write_transaction().await.unwrap();
        queries::runs::bot_asks::insert_in(&mut tx, &ask)
            .await
            .unwrap();
        queries::runs::bot_asks::finish_in(&mut tx, &mut ask, BotAskAnswer::Allowed)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(require_bot(&db, "scheduled", &request, &call).await.is_ok());
        assert!(require_bot(&db, "interactive", &request, &call)
            .await
            .is_err());
        let plain = serde_json::from_value(serde_json::json!({
            "chat_id": 1, "prompt": "Work", "execution_principal": "owner",
        }))
        .unwrap();
        assert!(bot_tool_scopes(&db, &plain, &call)
            .await
            .unwrap()
            .is_empty());
        let mut tx = db.write_transaction().await.unwrap();
        let mut rule = kanto_contracts::tools::policy::ToolRule::unrestricted(call.name.clone());
        rule.set_approval(kanto_contracts::tools::policy::ToolApproval::AlwaysAllow);
        let saved = queries::tool_policy_settings::save(
            &mut tx,
            "owner",
            &kanto_contracts::tools::policy::SaveToolPolicy {
                expected_revision: 0,
                policy: kanto_contracts::tools::policy::ToolPolicy {
                    rules: vec![rule],
                    internet: true,
                },
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let mut request = request;
        request.tool_policy_revision = Some(saved.revision);
        assert!(bot_tool_scopes(&db, &request, &call)
            .await
            .unwrap()
            .is_empty());
    }
}
