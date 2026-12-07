//! Freeze the selected profile's stack at admission; count only completed model turns.
use super::context::AdmittedRunRequest;
use crate::{
    conversations::StoredMessage,
    storage::db::{queries, Database},
};
use kanto_contracts::{
    bots::Bot,
    configuration::Configuration,
    conversations::transcript::PROMPT_REMINDER_ROLE,
    prompts::StackOwner,
    providers::wire::{ChatMessage, ChatRole},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reminder {
    body: String,
    #[serde(default)]
    names: Vec<String>,
    every: u16,
}

pub(crate) fn capture(
    request: &mut AdmittedRunRequest,
    configuration: &Configuration,
    bot: Option<&Bot>,
) -> anyhow::Result<String> {
    let (owner, own) = match bot.filter(|bot| bot.agent_id.is_empty()) {
        Some(bot) => (StackOwner::Bot(bot.id.clone()), bot.instructions.as_str()),
        None => {
            let id = bot
                .map(|bot| bot.agent_id.as_str())
                .or(request.agent_id.as_deref())
                .unwrap_or_else(|| configuration.primary_prompt_agent());
            let own = configuration
                .agents
                .iter()
                .find(|agent| agent.id == id)
                .map_or("", |agent| agent.prompt.as_str());
            (StackOwner::Agent(id.into()), own)
        }
    };
    let stack =
        crate::configuration::prompts::assemble(&configuration.preferences.prompts, &owner, own)?;
    request.prompt_reminder =
        (stack.remind_every > 0 && !stack.reminder.is_empty()).then_some(Reminder {
            body: stack.reminder,
            names: stack.reminder_prompt_names,
            every: stack.remind_every,
        });
    let mut system = stack.system;
    if let Some(bot) = bot {
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str(&bot.identity_prompt());
    }
    if !system.is_empty() {
        system.push_str("\n\n");
    }
    system.push_str(super::coordinator::SECRET_RULE);
    Ok(system)
}

pub(crate) fn scrub(
    request: &mut AdmittedRunRequest,
    scrubber: &crate::credentials::scrub::Scrubber,
) {
    if let Some(reminder) = &mut request.prompt_reminder {
        reminder.body = scrubber.redact_output(&reminder.body);
        for name in &mut reminder.names {
            *name = scrubber.redact_output(name);
        }
    }
}

pub(crate) async fn completed(
    database: &Database,
    request: &AdmittedRunRequest,
) -> anyhow::Result<u64> {
    if request.prompt_reminder.is_none() || request.fresh_retry.is_some() {
        return Ok(0);
    }
    queries::runs::count_completed_turns(database, request.chat_id).await
}

fn due(turn: u64, every: u16) -> bool {
    turn != 0 && every != 0 && turn % u64::from(every) == 0
}

pub(crate) async fn prepare(
    database: &Database,
    request: &AdmittedRunRequest,
    run: &str,
    previous_turns: u64,
    current_turn: usize,
) -> anyhow::Result<Option<ChatMessage>> {
    let Some(reminder) = request.prompt_reminder.as_ref() else {
        return Ok(None);
    };
    let next_turn = previous_turns
        .saturating_add(current_turn as u64)
        .saturating_add(1);
    if !due(next_turn, reminder.every) {
        return Ok(None);
    }
    super::service::require_current_authority(database, run).await?;
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        queries::runs::lifecycle::agent_run_status_in(&mut tx, run)
            .await?
            .as_deref()
            == Some("running"),
        "Run stopped; prompt reminder was not recorded."
    );
    let scrub = crate::credentials::scrub::Scrubber::load_in(&mut tx).await?;
    let body = scrub.redact_output(&reminder.body);
    queries::conversations::save_reminder_in(
        &mut tx,
        &StoredMessage {
            id: 0,
            chat_id: request.chat_id,
            role: PROMPT_REMINDER_ROLE.into(),
            content: body.clone(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            provider_payload_json: None,
            tool_presentation_json: None,
            steered: false,
            attachments: Vec::new(),
            bot_id: request.bot_id.clone(),
        },
        &reminder.names,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(message(body)))
}

/// The reminder as the model sees it, both when sent and when its saved row
/// is replayed into a later request.
pub(crate) fn message(body: String) -> ChatMessage {
    let mut message = ChatMessage::text(ChatRole::User, body);
    message.injected = true;
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_prompt_always_tells_the_model_not_to_print_saved_values() {
        let config = Configuration::default();
        let mut request = AdmittedRunRequest::from_intent(
            serde_json::from_value(
                serde_json::json!({"chat_id":0,"prompt":"hello","access_scope":"read_only"}),
            )
            .unwrap(),
        );
        let prompt = capture(&mut request, &config, None).unwrap();
        assert!(prompt.contains("Never print, write or send their values."));
        assert!(!prompt.contains("secret_list"));
    }

    #[test]
    fn cadence_uses_one_based_turns_at_the_stack_interval() {
        assert!(!due(0, 1));
        assert!(due(1, 1));
        assert!(!due(1, 2));
        assert!(due(2, 2));
        assert!(!due(3, 2));
        assert!(due(4, 2));
        assert!(!due(4, 0));
    }
}
