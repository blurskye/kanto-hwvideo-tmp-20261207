//! Voice is ordinary prepared chat admission, with turn identity committed by
//! the same writer as the run, user row, budget and original authority.
use super::*;
pub(crate) async fn admit(
    context: &RunContext<'_>,
    principal: &Principal,
    prepared: PreparedChat,
) -> anyhow::Result<AdmittedChatRun> {
    let admitted = persist_chat_admission_with_draft(context, principal, prepared, None).await?;
    start_committed_chat(context, &admitted).await?;
    Ok(admitted)
}
