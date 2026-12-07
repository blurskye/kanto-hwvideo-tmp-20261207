//! Disposable consent/admission helpers; no synthetic grant, executor or ledger.
use kanto_contracts::{
    configuration::{Configuration, OrdinaryChatBudget},
    runs::AgentChatIntent,
};
use kanto_runtime::{
    configuration::service, identity::caller::AuthenticatedCaller, resources::RuntimeResources,
    runs::coordinator::RunContext,
};

pub(super) async fn save(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    limits: OrdinaryChatBudget,
) -> Configuration {
    assert!(caller.runtime_matches(resources));
    caller.verify().await.unwrap();
    let mut value = service::load(&resources.store.database, caller.principal())
        .await
        .unwrap();
    let before = value.clone();
    value.preferences.chat_budget = Some(limits);
    let saved = service::save_verified(resources, caller, value)
        .await
        .unwrap();
    let mut preserved = saved.clone();
    preserved.revision = before.revision;
    preserved.preferences.chat_budget = before.preferences.chat_budget;
    assert_eq!(
        preserved, before,
        "consent changes only the budget and CAS revision"
    );
    saved
}

/// Reuse only PUBLIC selections from old fixture templates. Every caller queues
/// into a new chat with no bot, so the template's bot is left out. Frozen authority,
/// configuration, memory, instructions and tool captures are rebuilt by the
/// actual common preparer, never supplied by serialized fixture authority.
pub(super) async fn queue(
    context: &RunContext<'_>,
    run: &str,
    chat: i64,
    template: &super::super::AdmittedRunRequest,
) -> super::super::AdmittedRunRequest {
    let source = serde_json::to_value(template).unwrap();
    let mut public = serde_json::Map::new();
    for key in [
        "prompt",
        "mode",
        "access_scope",
        "agent_id",
        "preferred_provider_id",
        "preferred_account_id",
        "preferred_model_id",
        "thinking_variant",
        "speed_variant",
        "attachment_ids",
        "model_selection",
    ] {
        if let Some(value) = source.get(key) {
            public.insert(key.into(), value.clone());
        }
    }
    public.insert("chat_id".into(), chat.into());
    public.insert("workspace_id".into(), source["workspace_id"].clone());
    let intent: AgentChatIntent = serde_json::from_value(public.into()).unwrap();
    let accepted = kanto_runtime::configuration::queue_saved_chat_fixture(context, intent, run)
        .await
        .unwrap();
    assert_eq!(accepted.run_id, run);
    assert_eq!(accepted.chat_id, chat);
    let (_, captured, _, _, _) =
        kanto_runtime::runs::service::load_execution_fixture(context.database, run)
            .await
            .unwrap()
            .unwrap();
    captured
}
