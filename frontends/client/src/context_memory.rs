//! Named context-memory operations over the existing authenticated transport.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
pub mod original;
use kanto_contracts::memory::{MemoryIndexState, MemoryPage, MemorySettingsSnapshot};
macro_rules! operation {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $result:ty, $path:literal $(,)?) => {
        impl<T: Transport> ServiceConnection<T> {
            pub async fn $name(&self, $($arg: $ty),*) -> Result<$result, ClientError> {
                self.json($path, serde_json::json!({$(stringify!($arg): $arg),*})).await
            }
        }
    };
}
operation!(
    search_memory_by_meaning(
        scope: Option<String>,
        query: String,
        after: Option<String>,
    ) -> kanto_contracts::memory::MemoryFactPage,
    "/api/settings/context/memory/search-meaning"
);
operation!(
    forget_scoped_memory(scope: String, id: String) -> kanto_contracts::memory::ForgetMemoryResult,
    "/api/settings/context/memory/forget"
);
operation!(
    read_memory_file(scope: String) -> kanto_contracts::memory::MemoryFileContents,
    "/api/settings/context/memory/file/read"
);

fn valid_settings(value: &MemorySettingsSnapshot) -> bool {
    value.revision >= 0
        && value
            .settings
            .embedding_descriptor
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}
impl<T: Transport> ServiceConnection<T> {
    pub async fn ask_memory_agent(
        &self,
        chat_id: i64,
        question: String,
    ) -> Result<kanto_contracts::memory::MemoryAgentAnswer, ClientError> {
        use kanto_contracts::memory::{MAX_QUERY_BYTES, MAX_RECALL_ANSWER_BYTES};
        let question = question.trim();
        if chat_id < 0 || question.is_empty() || question.len() > MAX_QUERY_BYTES {
            return Err(ClientError::InvalidRequest);
        }
        let result: kanto_contracts::memory::MemoryAgentAnswer = self
            .json_with(
                "/api/settings/context/memory/ask",
                serde_json::json!({ "chat_id": chat_id, "question": question }),
                crate::service::Deadline::Unary(std::time::Duration::from_secs(60)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if result.answer.trim().is_empty()
            || result.answer.len() > MAX_RECALL_ANSWER_BYTES
            || result.matches.len() > 16
            || result.matches.iter().any(|note| {
                note.id.is_empty()
                    || note.id.len() > 256
                    || note.version == 0
                    || note.text.chars().count() > 600
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(result)
    }

    /// Ask the saved memory agent without opening a chat.
    pub async fn ask_scoped_memory_agent(
        &self,
        scope: Option<String>,
        question: String,
    ) -> Result<kanto_contracts::memory::ScopedMemoryAnswer, ClientError> {
        use kanto_contracts::memory::{MAX_QUERY_BYTES, MAX_RECALL_ANSWER_BYTES};
        let question = question.trim();
        if question.is_empty() || question.len() > MAX_QUERY_BYTES {
            return Err(ClientError::InvalidRequest);
        }
        let answer: kanto_contracts::memory::ScopedMemoryAnswer = self
            .json_with(
                "/api/settings/context/memory/ask-scoped",
                serde_json::json!({"scope": scope, "question": question}),
                crate::service::Deadline::Unary(std::time::Duration::from_secs(60)),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if answer.answer.trim().is_empty()
            || answer.answer.len() > MAX_RECALL_ANSWER_BYTES
            || answer.matches.len() > 16
            || answer.matches.iter().any(|note| {
                note.id.is_empty()
                    || note.id.len() > 200
                    || note.text.chars().count() > 600
                    || scope.as_ref().is_some_and(|scope| scope != &note.scope)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(answer)
    }

    /// Queue a local rebuild of one chat's memories, or every owned memory when
    /// `request.chat_id` is None; poll the index on the same scope for completion.
    pub async fn reembed_context_memory(
        &self,
        request: kanto_contracts::memory::ReembedMemory,
    ) -> Result<kanto_contracts::memory::ReembeddedMemory, ClientError> {
        let response: kanto_contracts::memory::ReembeddedMemory = self
            .json(
                "/api/settings/context/memory/reembed",
                serde_json::json!({"request":request}),
            )
            .await?;
        if response.request != request {
            return Err(ClientError::InvalidResponse);
        }
        Ok(response)
    }

    pub async fn context_memory_settings(&self) -> Result<MemorySettingsSnapshot, ClientError> {
        let value = self
            .json("/api/settings/context/memory/load", serde_json::json!({}))
            .await?;
        if !valid_settings(&value) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
}
operation!(
    search_memory_facts(
        scope: Option<String>,
        query: String,
        after: Option<String>,
    ) -> kanto_contracts::memory::MemoryFactPage,
    "/api/settings/context/memory/search"
);
operation!(
    inspect_context_memories(chat_id: i64, query: String, after: Option<String>) -> MemoryPage,
    "/api/settings/context/memory/inspect"
);
operation!(
    search_context_memories_by_meaning(
        chat_id: i64,
        query: String,
    ) -> kanto_contracts::memory::MemoryMeaningMatches,
    "/api/settings/context/memory/meaning"
);
operation!(
    context_memory_index(chat_id: Option<i64>) -> MemoryIndexState,
    "/api/settings/context/memory/index"
);
operation!(
    export_context_memory(chat_id: i64, after: Option<String>) -> MemoryPage,
    "/api/settings/context/memory/export"
);
operation!(
    initialize_context_embedding(
        operation_id: String,
        revision: i64,
        descriptor_id: String,
    ) -> kanto_contracts::memory::EmbeddingInitialization,
    "/api/settings/context/memory/initialize-embedding"
);
operation!(
    inspect_context_embedding(
        operation_id: String,
    ) -> kanto_contracts::memory::EmbeddingInitialization,
    "/api/settings/context/memory/embedding-status"
);
operation!(memory_knowledge_count() -> u64, "/api/settings/context/memory/knowledge-count");
#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn desktop_settings_calls_use_plain_wire_shapes() {
        use crate::bots::BotConnection;
        use crate::prompts::PromptStackPreviewConnection;
        use kanto_contracts::{memory::MemoryLayers, prompts::DraftBotPrompt};
        use serde_json::json;

        let connection = crate::in_process::InProcessConnection::from_dispatch(|path, body, _| {
            let (request, response) = match path {
                "/api/bots/context" => (
                    json!({"id":"scout"}),
                    json!({"id":"scout","name":"Scout","browser":true,"askRisky":false,
                        "secrets":["TOKEN"],"projects":[{"id":"lab","name":"Lab","made":false}],"channels":["Slack"]}),
                ),
                "/api/settings/context/memory/search-meaning" => (
                    json!({"scope":"you","query":"drawer","after":"fact-1"}),
                    json!({"facts":[{"id":"fact-2","scope":"you","path":["home"],"text":"In the drawer","at":3}],
                        "next_after":null}),
                ),
                "/api/settings/context/memory/ask-scoped" => (
                    json!({"scope":null,"question":"Where?"}),
                    json!({"answer":"In the drawer","matches":[{"id":"fact-2","scope":"you","text":"In the drawer"}]}),
                ),
                "/api/settings/context/memory/forget" => (
                    json!({"id":"fact-2","scope":"you"}),
                    json!({"forgotten":true}),
                ),
                "/api/settings/context/memory/file/read" => {
                    (json!({"scope":"project:12"}), json!({"content":"# Note"}))
                }
                "/api/app/prompts/stack/preview-draft" => (
                    json!({"draft":{"agent_id":null,"instructions":"Own","reminder":"Review",
                        "remind_every":3,"memory":{"file":true,"agent":false}}}),
                    json!({"system":"Own","reminder":"Review","remind_every":3,
                        "reminder_prompt_names":["Reminder"],"memory":{"file":true,"agent":false}}),
                ),
                _ => panic!("unexpected settings call: {path}"),
            };
            assert_eq!(body, request, "{path}");
            let bytes = serde_json::to_vec(&response).unwrap();
            Box::pin(async move { Ok(crate::in_process::InProcessBody::from_bytes(bytes)) })
        });

        let bot = connection.bot_context("scout".into()).await.unwrap();
        assert_eq!(bot.secrets, ["TOKEN"]);
        assert!(!bot.projects[0].made);
        let page = connection
            .search_memory_by_meaning(Some("you".into()), "drawer".into(), Some("fact-1".into()))
            .await
            .unwrap();
        assert_eq!(page.facts[0].id, "fact-2");
        assert!(page.next_after.is_none());
        let answer = connection
            .ask_scoped_memory_agent(None, " Where? ".into())
            .await
            .unwrap();
        assert_eq!(answer.matches[0].scope, "you");
        assert!(
            connection
                .forget_scoped_memory("you".into(), "fact-2".into())
                .await
                .unwrap()
                .forgotten
        );
        assert_eq!(
            connection
                .read_memory_file("project:12".into())
                .await
                .unwrap()
                .content,
            "# Note"
        );
        let preview = connection
            .preview_draft_prompt_stack(DraftBotPrompt {
                agent_id: None,
                instructions: "Own".into(),
                reminder: "Review".into(),
                remind_every: 3,
                memory: MemoryLayers::FOLDER,
            })
            .await
            .unwrap();
        assert_eq!(preview.reminder_prompt_names, ["Reminder"]);
    }

    #[tokio::test]
    async fn memory_save_requires_matching_revision_and_exact_settings_ack() {
        use kanto_contracts::memory::{operations::*, MemoryLayers};
        use original::{reference, MemoryOperationsConnection};
        let connection = crate::in_process::InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, SUBMIT);
            assert!(body.get("principal").is_none());
            let submitted: SubmitMemoryOperation =
                serde_json::from_value(body["submitted"].clone()).unwrap();
            let MemoryOperationIntent::Settings(mut request) = submitted.intent else {
                panic!("settings intent");
            };
            request.value.revision += 1;
            request.value.settings.layers = MemoryLayers::LEARNER;
            let status = MemoryOperationStatus {
                reference: submitted.reference,
                expected_revision: Some(4),
                outcome: MemoryOperationOutcome::ConfirmedSettings(request.value),
            };
            let bytes = serde_json::to_vec(&status).unwrap();
            Box::pin(async move { Ok(crate::in_process::InProcessBody::from_bytes(bytes)) })
        });
        let value = MemorySettingsSnapshot {
            revision: 4,
            settings: Default::default(),
        };
        assert_eq!(value.settings.layers, MemoryLayers::FOLDER);
        let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
            operation_id: "original-save".into(),
            value,
        });
        let submitted = SubmitMemoryOperation {
            reference: reference("a".repeat(32), &intent).unwrap(),
            intent,
        };
        assert!(matches!(
            connection.submit_memory_operation(submitted).await,
            Err(ClientError::InvalidResponse)
        ));
    }
}
