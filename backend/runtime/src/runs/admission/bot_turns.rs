//! The later bots of a group message. When one message @mentions several bots, the
//! first answers at once and the rest wait in `chat_bot_turns`. Each waiting bot is
//! admitted here once the run before it has finished, as its own run: its own agent,
//! model, engine, project grants and secrets, answering the same user message under
//! the authority that message was accepted with.
use super::{prepare_follow_up, save_chat_run};
use crate::configuration::service::Failure as ConfigurationFailure;
use crate::identity::{IdentityService, Principal};
use crate::runs::{context::AdmittedRunRequest, coordinator::RunContext};
use crate::storage::db::queries::bots as queries;
use kanto_contracts::runs::AgentChatIntent;

/// At most this many bots are prepared per dispatcher tick.
const PASS: i64 = 8;

/// Admit one page of ready turns, returning the cursor for the next tick.
/// Refusals are recorded and dropped; transient faults stay queued.
pub(crate) async fn reconcile(context: &RunContext<'_>, mut after: i64) -> i64 {
    if context.handles.lifecycle.is_stopping() {
        return after;
    }
    if let Err(error) = queries::drop_dead_turns(context.database).await {
        tracing::warn!(%error, "Dropping stopped bot turns failed");
    }
    let turns = match queries::ready_turns(context.database, after, PASS).await {
        Ok(turns) => turns,
        Err(error) => {
            tracing::warn!(%error, "Bot turn discovery failed");
            return after;
        }
    };
    let wrap = turns.len() < PASS as usize;
    for (turn, chat, bot, previous) in turns {
        if context.handles.lifecycle.is_stopping() {
            return after;
        }
        after = turn;
        match admit(context, chat, &bot, &previous).await {
            Ok(run) => {
                if let Err(error) =
                    crate::runs::coordinator::ensure_run_started(context, &run).await
                {
                    tracing::warn!(chat, %run, %error, "A bot's turn could not be started");
                }
            }
            Err(error)
                if error.is::<super::ShuttingDown>()
                    || matches!(
                        error.downcast_ref::<ConfigurationFailure>(),
                        Some(ConfigurationFailure::Conflict)
                    ) =>
            {
                // Prepare again after restart or against the saved configuration.
            }
            Err(error) if super::is_refusal(&error) => {
                tracing::warn!(chat, %bot, %error, "A bot's turn was not admitted");
                let message = if error.is::<super::ModelUnavailable>() {
                    "This bot couldn't reply because its model is unavailable."
                } else {
                    "This bot couldn't reply."
                };
                if let Err(error) =
                    queries::discard_turn(context.database, turn, chat, &bot, message).await
                {
                    tracing::warn!(%error, "Dropping a refused bot turn failed");
                }
            }
            Err(error) => {
                tracing::warn!(chat, %bot, %error, "A bot's turn could not be admitted");
            }
        }
    }
    if wrap {
        0
    } else {
        after
    }
}

/// Admit `bot`'s turn as a new run behind `previous`, which answered the same message.
async fn admit(
    context: &RunContext<'_>,
    chat: i64,
    bot: &str,
    previous: &str,
) -> anyhow::Result<String> {
    let (_, stored, ..) =
        crate::storage::db::queries::runs::agent_run_execution(context.database, previous)
            .await?
            .ok_or_else(|| anyhow::anyhow!("The run this turn follows is gone."))?;
    // Decoding these already-read bytes cannot fail transiently. Do not expose
    // malformed snapshot contents in logs or the chat.
    let before = AdmittedRunRequest::decode_stored_snapshot(&stored)
        .map_err(|_| anyhow::anyhow!("The previous bot run's saved context is invalid."))?;
    anyhow::ensure!(
        before.chat_id == chat
            && before.workflow.is_none()
            && before.voice_call.is_none()
            && before.connector_delegation.is_none(),
        "This message's other bots cannot answer automatically."
    );
    let user = before.execution_principal.clone().unwrap_or_default();
    let role = IdentityService::new(context.database.clone())
        .user_role(&user)
        .await?
        .filter(|role| role.as_str() == "admin")
        .ok_or_else(|| {
            anyhow::anyhow!("The message's owner is no longer an enabled administrator.")
        })?;
    let principal = Principal::verified(user, role);
    let intent = AgentChatIntent {
        project_directory_id: before.project_directory_id.clone(),
        preferred_account_id: None,
        model_selection: None,
        chat_id: chat,
        bot_id: Some(bot.to_owned()),
        access_scope: before
            .access_scope
            .ok_or_else(|| anyhow::anyhow!("The message has no recorded access."))?,
        mode: before.mode,
        prompt: before.prompt.clone(),
        agent_id: None,
        preferred_provider_id: None,
        preferred_model_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        codemode: before
            .configuration
            .as_ref()
            .map(|configuration| configuration.preferences.model_rules.all.codemode()),
        worktree: before.worktree.as_ref().map(|tree| tree.path.clone()),
    };
    let prepared = prepare_follow_up(context, &principal, intent, previous).await?;
    let admitted = save_chat_run(context, &principal, prepared, None, None, None, None)
        .await?
        .admitted;
    Ok(admitted.run_id)
}

#[cfg(test)]
mod tests;
