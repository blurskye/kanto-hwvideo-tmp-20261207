use super::*;
use kanto_contracts::providers::wire::{ChatResponse, FinishReason};

#[test]
fn prompt_cache_identity_is_stable_and_scoped() {
    let key = cache_identity("runtime-a", "owner-a", "account-a", 42);
    assert_eq!(key.len(), 64);
    assert_eq!(key, cache_identity("runtime-a", "owner-a", "account-a", 42));
    for other in [
        cache_identity("runtime-b", "owner-a", "account-a", 42),
        cache_identity("runtime-a", "owner-b", "account-a", 42),
        cache_identity("runtime-a", "owner-a", "account-b", 42),
        cache_identity("runtime-a", "owner-a", "account-a", 43),
    ] {
        assert_ne!(key, other);
    }
    assert_ne!(
        cache_identity("ab", "c", "d", 1),
        cache_identity("a", "bc", "d", 1)
    );
}

#[tokio::test]
async fn selected_stack_only_includes_own_text_on_a_fresh_machine() {
    let db = crate::storage::db::Database::connect("sqlite::memory:")
        .await
        .unwrap();
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    let cfg = crate::configuration::service::current(&db).await.unwrap();
    let selected = kanto_contracts::prompts::StackOwner::Agent(cfg.primary_prompt_agent().into());
    let assembled = crate::configuration::prompts::assemble(
        &cfg.preferences.prompts,
        &selected,
        "Prefer short answers.",
    )
    .unwrap();
    assert_eq!(assembled.system, "Prefer short answers.");
    assert!(assembled.reminder.is_empty());
    assert_eq!(assembled.remind_every, 0);
}

#[test]
fn plan_mode_is_explicit_compact_and_non_mutating() {
    use kanto_contracts::runs::AgentRunMode;
    assert_eq!(mode_instructions(AgentRunMode::Build), "");
    let prompt = mode_instructions(AgentRunMode::Plan);
    for required in [
        "Planning mode:",
        "decision-complete",
        "captured access scope",
        "otherwise present the plan as text",
        "Do not edit files",
        "run commands, or delegate work",
        "do not ask whether to proceed",
    ] {
        assert!(prompt.contains(required));
    }
    assert!(prompt.split_whitespace().count() < 60);
}

#[test]
fn detects_short_repeated_tool_cycles_without_stopping_the_run() {
    let values = |items: &[&str]| {
        items
            .iter()
            .map(|value| (*value).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(repeated_tool_cycle(&values(&["a", "a"])), None);
    assert_eq!(repeated_tool_cycle(&values(&["a", "a", "a"])), Some(1));
    assert_eq!(
        repeated_tool_cycle(&values(&["a", "b", "a", "b", "a", "b"])),
        Some(2)
    );
    assert_eq!(
        repeated_tool_cycle(&values(&["a", "b", "c", "a", "b", "c", "a", "b", "c"])),
        Some(3)
    );
    assert_eq!(
        repeated_tool_cycle(&values(&["a", "b", "c", "a", "b", "c", "a", "b", "d"])),
        None
    );
    assert!(loop_recovery_prompt(3).contains("Do not repeat this cycle"));
}

#[test]
fn selected_model_is_not_silently_replaced_by_provider_fallback() {
    let mut models = vec!["ling".into(), "mimo".into()];
    restrict_to_selected_model(
        "opencode-free",
        &mut models,
        Some("opencode-free"),
        Some("ling"),
    )
    .unwrap();
    assert_eq!(models, vec!["ling"]);
}

#[test]
fn promotes_reasoning_when_provider_returns_no_answer_channel() {
    let mut turn = AgentTurn {
        public_tool_calls: None,
        replay: None,
        context_tokens: None,
        response: ChatResponse {
            finish_reason: None,
            text: String::new(),
            tool_calls: vec![],
            ..Default::default()
        },
        thinking: "Hello again!".into(),
        finish_reason: Some(FinishReason::Stop),
    };
    assert!(promote_orphaned_thinking(&mut turn));
    assert_eq!(turn.response.text, "Hello again!");
    assert!(turn.thinking.is_empty());
}

#[test]
fn truncated_reasoning_is_not_promoted_to_an_answer() {
    let mut turn = AgentTurn {
        public_tool_calls: None,
        response: ChatResponse {
            finish_reason: None,
            text: String::new(),
            tool_calls: vec![],
            ..Default::default()
        },
        replay: None,
        context_tokens: None,
        thinking: "unfinished internal reasoning".into(),
        finish_reason: Some(FinishReason::Length),
    };
    assert!(!promote_orphaned_thinking(&mut turn));
    assert!(turn.response.text.is_empty());
}

#[test]
fn unknown_finish_reasoning_is_not_promoted_to_an_answer() {
    let mut turn = AgentTurn {
        public_tool_calls: None,
        response: ChatResponse {
            finish_reason: None,
            text: String::new(),
            tool_calls: vec![],
            ..Default::default()
        },
        replay: None,
        context_tokens: None,
        thinking: "unfinished internal reasoning".into(),
        finish_reason: Some(FinishReason::Unknown),
    };
    assert!(!promote_orphaned_thinking(&mut turn));
    assert!(turn.response.text.is_empty());
}

/// Execution errors settle through one typed decision: cancellation and
/// runtime interruption stay distinct from an ordinary failure so shutdown
/// never fabricates completion or rewrites a durable cancellation.
#[test]
fn execution_errors_map_to_one_terminal_decision() {
    use crate::runs::lifecycle::TerminalStatus;
    assert_eq!(
        terminal_for_run_error(&RunCancelled.into()),
        TerminalStatus::Cancelled
    );
    assert_eq!(
        terminal_for_run_error(&crate::runs::cancellation::RuntimeStopping.into()),
        TerminalStatus::Interrupted
    );
    assert_eq!(
        terminal_for_run_error(&anyhow::anyhow!("provider stream failed")),
        TerminalStatus::Failed
    );
}

#[test]
fn secret_prompt_line_points_to_discovery_without_listing_policy_names() {
    assert_eq!(super::secret_prompt_line(&[], false), None);
    let line = super::secret_prompt_line(&["GITHUB_TOKEN".to_owned()], false).unwrap();
    assert_eq!(super::secret_prompt_line(&[], true), Some(line));
    assert!(!line.contains("GITHUB_TOKEN"));
    assert!(line.contains(
        "In Codemode, use secret.list() inside exec to find saved secrets for shell.execute()"
    ));
    assert!(
        line.contains("For direct calls, use secret_list to find saved secrets for command_run")
    );
    assert!(line.contains("Pass only the names in the secrets argument."));
    assert!(!line.contains("Never print, write or send their values."));
    assert!(super::SECRET_RULE.contains("Never print, write or send their values."));
    assert!(!line.contains('\n'));
}
