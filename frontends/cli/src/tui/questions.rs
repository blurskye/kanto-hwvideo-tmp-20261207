//! Answer or dismiss the question shown in the composer without editing its draft.
use super::*;
use kanto_contracts::runs::questions::{AnswerQuestion, DismissQuestion};

pub(super) enum QuestionAction {
    Answer(AnswerQuestion),
    Dismiss(DismissQuestion),
}

impl TuiApp {
    pub(super) fn submit_bot_ask(&mut self, id: String, allow: bool) {
        use kanto_client::bots::BotConnection;
        if let Some(runtime) = self.state.runtime.clone() {
            if let Ok(owner) = self
                .sessions
                .capture_request(self.selected_id(), RequestKind::Mutation)
            {
                let sender = self.sender.clone();
                runtime.spawn(async move {
                    let result = owner
                        .session
                        .connection()
                        .answer_bot_ask(id.clone(), allow)
                        .await;
                    let _ = sender.send(Completion::BotAskAnswer(owner, id, result));
                });
                return;
            }
        }
        self.selected_mut()
            .transcript
            .transcript
            .bot_ask_answer_failed(id);
    }

    pub(super) fn composer_question_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        let view = &self.selected().transcript;
        if (self.sidebar.visible && self.sidebar.focused)
            || !matches!(view.focus, FocusTarget::Composer | FocusTarget::Transcript)
            || view.inspector.is_some()
            || view.read_surface.is_some()
        {
            return Ok(false);
        }
        let (handled, action) = self
            .selected_mut()
            .transcript
            .transcript
            .question_event(event);
        let Some(action) = action else {
            return Ok(handled);
        };
        let (id, failure) = match &action {
            QuestionAction::Answer(answer) => (&answer.question_id, "Couldn't send the answer."),
            QuestionAction::Dismiss(dismiss) => {
                (&dismiss.question_id, "Couldn't dismiss the question.")
            }
        };
        let id = id.clone();
        let (_, question) = self
            .selected()
            .transcript
            .transcript
            .pending_question()
            .expect("question action has a pending question");
        let (chat_id, run_id, call_id) = (
            question.chat_id,
            question.run_id.clone(),
            question.tool_call_id.clone(),
        );
        let Some(runtime) = self.state.runtime.clone() else {
            self.selected_mut()
                .transcript
                .transcript
                .question_submitting(&id, false, Some(failure));
            return Ok(true);
        };
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::Mutation)?;
        self.selected_mut()
            .transcript
            .transcript
            .question_submitting(&id, true, None);
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let connection = owner.session.connection();
            let result = match action {
                QuestionAction::Answer(answer) => connection.answer_question(answer).await,
                QuestionAction::Dismiss(dismiss) => {
                    connection
                        .dismiss_question(&dismiss.run_id, &dismiss.question_id)
                        .await
                }
            };
            let result = result.and_then(|question| {
                if question.chat_id == chat_id
                    && question.run_id == run_id
                    && question.tool_call_id == call_id
                {
                    Ok(question)
                } else {
                    Err(ClientError::InvalidResponse)
                }
            });
            let _ = sender.send(Completion::QuestionAnswer(owner, id, failure, result));
        });
        Ok(true)
    }
}
