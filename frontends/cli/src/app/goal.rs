//! Save, show or clear a goal and consume its follow-up planning run.

use super::{
    prompt::submit_prompt,
    run_output::{consume_run, for_terminal_output, terminal_safe, Answers},
    PromptOptions,
};
use crate::connection::{Session, Target};
use std::io::Write;

/// Save/show/clear a goal and, when a value was set, open its planning run.
///
/// The goal is committed before planning starts. Opening the read-only
/// planning run is a separate follow-up, but it is required by the goal
/// command: once `run/start` leaves the client, a rejection and a lost response
/// are indistinguishable, so an admission that cannot be confirmed preserves
/// the saved goal yet still fails the command. Nothing is retried automatically.
pub(super) async fn run_goal(
    session: &Session,
    target: &Target,
    chat: Option<i64>,
    clear: bool,
    value: Vec<String>,
    answers: Option<Answers<'_>>,
    output: &mut impl Write,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    use kanto_frontend_shared::commands::goal::GoalCommand;
    let plan_after = (!clear && !value.is_empty()).then(|| value.join(" "));
    let command = if clear {
        GoalCommand::Clear
    } else if let Some(value) = plan_after.as_ref() {
        GoalCommand::Set(value.clone())
    } else {
        GoalCommand::Show
    };
    let goal = session
        .apply_goal(chat.unwrap_or(0), command, None)
        .await
        .into_current(session)?;
    writeln!(
        output,
        "{}",
        for_terminal_output(crate::commands::goal::render(&goal))
    )?;
    let Some(request) = plan_after else {
        return Ok(());
    };
    let options = PromptOptions {
        files: Vec::new(),
        prompt: format!("/plan {request}"),
        chat_id: goal.chat_id,
        agent: None,
        provider: None,
        model: None,
        account: None,
        thinking: None,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::default(),
        json: false,
    };
    match submit_prompt(session, options, error).await {
        Ok(started) => {
            consume_run(
                session,
                target,
                &started.run_id,
                started.chat_id,
                started.json,
                answers,
                output,
                error,
            )
            .await
        }
        Err(plan_error) => {
            writeln!(
                error,
                "kanto: goal saved to chat {} · version {}, but couldn't confirm planning started ({}). Check the chat before trying again.",
                goal.chat_id, goal.revision, terminal_safe(&plan_error.to_string())
            )?;
            Err(plan_error.context("goal saved, but could not confirm the planning run started"))
        }
    }
}

#[cfg(test)]
mod tests;
