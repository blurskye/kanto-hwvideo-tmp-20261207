//! Resolve an already accepted question on the captured connection.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::runs::questions::{
    AnswerQuestion, DismissQuestion, PendingQuestion, QuestionStatus,
};

impl<T: Transport> ServiceConnection<T> {
    pub async fn answer_question(
        &self,
        answer: AnswerQuestion,
    ) -> Result<PendingQuestion, ClientError> {
        if answer.question_id.is_empty() || answer.answers.is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        let result: PendingQuestion = self
            .json(
                "/api/agent/run/question/answer",
                serde_json::to_value(&answer).map_err(|_| ClientError::InvalidRequest)?,
            )
            .await?;
        // The server can redact answer text without changing the number of selections.
        let matches_shape = result.answers.as_ref().is_some_and(|answers| {
            answers.len() == answer.answers.len()
                && answers
                    .iter()
                    .zip(&answer.answers)
                    .all(|(saved, sent)| saved.len() == sent.len())
        });
        if result.id != answer.question_id
            || result.status != QuestionStatus::Answered
            || result.answered_at.is_none()
            || !matches_shape
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }

    pub async fn dismiss_question(
        &self,
        run_id: &str,
        question_id: &str,
    ) -> Result<PendingQuestion, ClientError> {
        if run_id.is_empty() || question_id.is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        let request = DismissQuestion {
            run_id: run_id.to_owned(),
            question_id: question_id.to_owned(),
        };
        let result: PendingQuestion = self
            .json(
                "/api/agent/run/question/dismiss",
                serde_json::json!(request),
            )
            .await?;
        if result.run_id != run_id
            || result.id != question_id
            || result.status != QuestionStatus::Dismissed
            || result.answers.is_some()
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }
}
