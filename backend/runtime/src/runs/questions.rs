//! Ask, wait and answer. SQLite owns the answer; Notify only wakes its waiter.
use crate::{
    resources::RuntimeHandles,
    storage::db::{queries::runs::questions as queries, Database},
};
use kanto_contracts::runs::questions::*;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

/// How often a waiting ask rereads its durable answer. A committed answer whose
/// wake-up was lost must still be seen, so Notify only lowers the latency.
const RECHECK: Duration = Duration::from_millis(500);

pub(crate) const NOBODY_TO_ASK: &str =
    "Nobody can answer questions in this run. Decide yourself and say what you chose in your reply.";

struct Waiter<'a> {
    handles: &'a RuntimeHandles,
    id: String,
}
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.handles
            .questions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

pub(crate) async fn ask(
    database: &Database,
    handles: &RuntimeHandles,
    run: &str,
    chat: i64,
    call: &str,
    input: AskUser,
    handoff: Option<HandoffTarget>,
) -> anyhow::Result<String> {
    input.validate().map_err(anyhow::Error::msg)?;
    let id = crate::runs::service::new_run_id();
    let notify = Arc::new(Notify::new());
    handles
        .questions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone(), notify.clone());
    let _waiter = Waiter {
        handles,
        id: id.clone(),
    };
    let question = PendingQuestion {
        id: id.clone(),
        chat_id: chat,
        run_id: run.into(),
        tool_call_id: call.into(),
        handoff,
        questions: input.questions.clone(),
        created_at: crate::storage::unix_timestamp()? as i64,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    };
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        !handles.engine_intake_closed(run),
        "The tool connection closed."
    );
    // The tools are the same for every run in a chat, so a scheduled or
    // delegated run can still call this; nobody is there to answer it.
    anyhow::ensure!(queries::eligible_in(&mut tx, run).await?, NOBODY_TO_ASK);
    let _pause = crate::codemode::pause_for_question();
    queries::insert_in(&mut tx, &question).await?;
    tx.commit().await?;
    let deadlines = crate::codemode::script_deadlines();
    let result = async {
        loop {
            let question = queries::load_in(&mut database.transaction().await?, &id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Question is unavailable."))?;
            match question.status {
                QuestionStatus::Answered => {
                    return Ok(input.format_answers(question.answers.as_deref().unwrap_or_default()))
                }
                QuestionStatus::Dismissed => return Ok(r#"{"dismissed":true}"#.into()),
                QuestionStatus::Cancelled => anyhow::bail!("The user stopped the run."),
                QuestionStatus::Pending => {}
            }
            tokio::select! {
                _ = notify.notified() => {},
                () = tokio::time::sleep(RECHECK) => {},
                _ = crate::runs::cancellation::wait_for_cancellation(database, run, &handles.lifecycle) => {
                    anyhow::bail!("The user stopped the run.");
                }
                _ = handles.wait_for_engine_intake_close(run) => {
                    anyhow::bail!("The tool connection closed.");
                }
                _ = crate::codemode::wait_for_question_close(&deadlines) => {
                    anyhow::bail!("The script stopped waiting for an answer.");
                }
                _ = crate::codemode::wait_for_script_end() => {
                    anyhow::bail!("The script stopped.");
                }
            }
        }
    }
    .await;
    if result.is_err() {
        let mut tx = database.write_transaction().await?;
        if let Some(mut question) = queries::load_in(&mut tx, &id).await? {
            if question.status == QuestionStatus::Pending {
                queries::finish_in(&mut tx, &mut question, queries::Resolution::Cancelled).await?;
            }
        }
        tx.commit().await?;
    }
    result
}

/// The saved resolution is not the submitted answer.
#[derive(Debug)]
pub struct AnswerConflict;

impl std::fmt::Display for AnswerConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("This question has already been resolved.")
    }
}

impl std::error::Error for AnswerConflict {}

pub async fn answer(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    answer: AnswerQuestion,
) -> anyhow::Result<PendingQuestion> {
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Question belongs to another runtime."
    );
    let database = &resources.store.database;
    // Secret changes take this lock before the writer too. Keep values and the
    // public answer consistent until the question and its event commit.
    let _secrets = resources.credentials.operations().lock().await;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let mut question = queries::load_in(&mut tx, &answer.question_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Question is unavailable."))?;
    let status = crate::storage::db::queries::runs::observation::scoped_state_in(
        &mut tx,
        caller.principal().user_id(),
        &question.run_id,
    )
    .await?;
    anyhow::ensure!(
        status.is_some(),
        "Question is not available to this chat owner or the run has stopped."
    );
    if question.status != QuestionStatus::Pending {
        if question.status == QuestionStatus::Answered
            && question.answers.as_ref() == Some(&answer.answers)
        {
            return Ok(question);
        }
        return Err(AnswerConflict.into());
    }
    AskUser {
        questions: question.questions.clone(),
    }
    .validate_answers(&answer.answers)
    .map_err(anyhow::Error::msg)?;
    let request = crate::storage::db::queries::runs::admission::running_request_in(
        &mut tx,
        &question.run_id,
        question.chat_id,
    )
    .await?;
    let values = crate::credentials::scrub::Scrubber::load_in(&mut tx).await;
    let mut answers = answer.answers;
    for text in answers.iter_mut().flatten() {
        *text = match &values {
            Ok(values) => values.redact_answer(text),
            Err(_) => "Saved-secret check failed, so this answer was withheld.".into(),
        };
    }
    anyhow::ensure!(
        serde_json::to_vec(&answers)?.len() <= MAX_ANSWER_BYTES,
        "The answers are too large. Shorten them and try again."
    );
    queries::finish_in(
        &mut tx,
        &mut question,
        queries::Resolution::Answered(answers),
    )
    .await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    wake_waiter(&resources.handles, &question.id);
    Ok(question)
}

#[derive(Debug)]
pub enum DismissFailure {
    Forbidden,
    QuestionNotPending,
    Other(anyhow::Error),
}

impl From<anyhow::Error> for DismissFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

pub async fn dismiss(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    request: DismissQuestion,
) -> Result<PendingQuestion, DismissFailure> {
    if !caller.runtime_matches(resources) {
        return Err(DismissFailure::Forbidden);
    }
    let mut tx = resources.store.database.write_transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| DismissFailure::Forbidden)?;
    let status = crate::storage::db::queries::runs::observation::scoped_state_in(
        &mut tx,
        caller.principal().user_id(),
        &request.run_id,
    )
    .await?
    .ok_or(DismissFailure::Forbidden)?;
    let mut question = queries::load_in(&mut tx, &request.question_id)
        .await?
        .filter(|question| question.run_id == request.run_id)
        .ok_or(DismissFailure::QuestionNotPending)?;
    match question.status {
        QuestionStatus::Dismissed => return Ok(question),
        QuestionStatus::Pending if status == "running" => {}
        _ => return Err(DismissFailure::QuestionNotPending),
    }

    queries::finish_in(&mut tx, &mut question, queries::Resolution::Dismissed).await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| DismissFailure::Forbidden)?;
    tx.commit().await?;
    wake_waiter(&resources.handles, &question.id);
    Ok(question)
}

fn wake_waiter(handles: &RuntimeHandles, id: &str) {
    if let Some(notify) = handles
        .questions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
    {
        notify.notify_one();
    }
}
