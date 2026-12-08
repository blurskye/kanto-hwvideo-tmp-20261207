//! Typed private calls. The original owner and caller's immutable request fence
//! are checked immediately before dispatch and after every success OR failure.
use super::*;
use kanto_client::{connection::ClientError, context_memory::original::MemoryOperationsConnection};

pub(super) enum Attempt<T> {
    NotDispatched(ClientError),
    Received(Result<T, ClientError>),
}
async fn validate(owner: &RequestOwner, current: &impl Fn() -> bool) -> Result<(), ClientError> {
    owner.revalidate().await?;
    if owner.current() && current() {
        Ok(())
    } else {
        Err(ClientError::StaleContext)
    }
}
macro_rules! read {
    ($name:ident($($arg:ident:$ty:ty),* $(,)?) -> $result:ty, $method:ident $(,)?) => {
        pub(super) async fn $name(owner:&RequestOwner, current:impl Fn()->bool, $($arg:$ty),*) -> Result<$result,ClientError> {
            validate(owner,&current).await?;
            let result=owner.endpoint()?.$method($($arg),*).await;
            validate(owner,&current).await.map_err(|_|ClientError::StaleContext)?;
            result
        }
    };
}
macro_rules! write {
    ($name:ident($($arg:ident:$ty:ty),* $(,)?) -> $result:ty, $method:ident $(,)?) => {
        pub(super) async fn $name(owner:&RequestOwner, current:impl Fn()->bool, $($arg:$ty),*) -> Attempt<$result> {
            if let Err(error)=validate(owner,&current).await { return Attempt::NotDispatched(error); }
            let endpoint=match owner.endpoint() {Ok(endpoint)=>endpoint,Err(error)=>return Attempt::NotDispatched(error)};
            let result=endpoint.$method($($arg),*).await;
            if validate(owner,&current).await.is_err() { return Attempt::Received(Err(ClientError::StaleContext)); }
            Attempt::Received(result)
        }
    };
}
read!(settings()->MemorySettingsSnapshot,context_memory_settings);
read!(descriptors()->Vec<EmbeddingDescriptor>,list_embedding_descriptors);
pub(super) async fn records(
    owner: &RequestOwner,
    current: impl Fn() -> bool,
    chat: i64,
    query: String,
    after: Option<String>,
) -> Result<MemoryPage, ClientError> {
    validate(owner, &current).await?;
    let result = owner
        .endpoint()?
        .inspect_context_memories(chat, query, after.clone())
        .await;
    validate(owner, &current)
        .await
        .map_err(|_| ClientError::StaleContext)?;
    let page = result?;
    let mut last = after.as_deref().unwrap_or("");
    for record in &page.records {
        if record.id.as_str() <= last {
            return Err(ClientError::InvalidResponse);
        }
        last = &record.id;
    }
    if page.more && page.records.is_empty() {
        return Err(ClientError::InvalidResponse);
    }
    Ok(page)
}
read!(knowledge_count() -> u64, memory_knowledge_count);
read!(
    ask(chat: i64, question: String) -> kanto_contracts::memory::MemoryAgentAnswer,
    ask_memory_agent
);
read!(
    meaning(chat: i64, query: String) -> kanto_contracts::memory::MemoryMeaningMatches,
    search_context_memories_by_meaning
);
read!(
    embedding_status(id: String) -> kanto_contracts::memory::EmbeddingInitialization,
    inspect_context_embedding
);
write!(
    submit(request: SubmitMemoryOperation) -> MemoryOperationStatus,
    submit_memory_operation
);
write!(
    initialize(
        id: String,
        revision: i64,
        descriptor: String,
    ) -> kanto_contracts::memory::EmbeddingInitialization,
    initialize_context_embedding
);
read!(
    index(chat: Option<i64>) -> kanto_contracts::memory::MemoryIndexState,
    context_memory_index
);
write!(
    reembed(
        request: kanto_contracts::memory::ReembedMemory,
    ) -> kanto_contracts::memory::ReembeddedMemory,
    reembed_context_memory
);
read!(
    export(chat: i64, after: Option<String>) -> MemoryPage,
    export_context_memory
);
