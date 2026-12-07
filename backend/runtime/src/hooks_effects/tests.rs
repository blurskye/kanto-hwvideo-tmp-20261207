use super::*;
use kanto_contracts::tools::project::CommandOutcome;
mod supervised;
#[test]
fn copy_hooks_run_their_exact_argv_through_the_shell() {
    assert_eq!(
        shell_line(
            "/usr/bin/fmt",
            &["--check".into(), "it's $HOME; rm -rf /".into()]
        ),
        "exec '/usr/bin/fmt' '--check' 'it'\\''s $HOME; rm -rf /'"
    );
    assert_eq!(shell_line("tool", &[]), "exec 'tool'");
}
#[test]
fn factual_hook_classification_never_passes_partial_or_unknown_cleanup() {
    let mut result = command::CommandResult {
        outcome: CommandOutcome {
            scope: "owned-fixture".into(),
            status: CommandStatus::Exited,
            exit_code: Some(0),
            signal: None,
            stdout_bytes: 0,
            stderr_bytes: 0,
            output_lossy: false,
            output_truncated: false,
            cleanup_confirmed: true,
        },
        stdout: "untrusted process output including a fixture-secret".into(),
        stderr: String::new(),
        detail: None,
    };
    assert_eq!(classify(&result), HookEffectResult::Passed);
    result.outcome.cleanup_confirmed = false;
    assert_eq!(classify(&result), HookEffectResult::Unknown);
    result.outcome.cleanup_confirmed = true;
    result.outcome.exit_code = Some(7);
    assert_eq!(classify(&result), HookEffectResult::Denied);
    for status in [CommandStatus::OutputLimit, CommandStatus::Failed] {
        result.outcome.status = status;
        assert_eq!(classify(&result), HookEffectResult::Unknown);
    }
    result.outcome.status = CommandStatus::TimedOut;
    assert_eq!(classify(&result), HookEffectResult::TimedOut);
    result.outcome.status = CommandStatus::Cancelled;
    assert_eq!(classify(&result), HookEffectResult::Cancelled);
    result.outcome.status = CommandStatus::Exited;
    result.outcome.exit_code = None;
    assert_eq!(classify(&result), HookEffectResult::Unknown);
    result.outcome.signal = Some(15);
    assert_eq!(classify(&result), HookEffectResult::Denied);
}
#[test]
fn installed_named_consumer_support_is_not_a_default_or_output_readback() {
    let mut draft = crate::hooks::tests::draft(kanto_contracts::hooks::HookEventKind::BeforeTool);
    draft.scope = kanto_contracts::hooks::HookScope::Project {
        directory_id: "directory".into(),
    };
    draft.action = kanto_contracts::hooks::HookAction::Command {
        command: kanto_contracts::hooks::HookCommand {
            executable: "/fixture/not-executed".into(),
            arguments: vec![],
            cwd: ".".into(),
            secrets: vec![kanto_contracts::hooks::HookSecretBinding {
                secret_id: "named".into(),
                expected_revision: 1,
                environment_name: "POLICY_TOKEN".into(),
            }],
        },
    };
    let mut installation = HookInstallation {
        events: crate::hooks::NATIVE_EVENTS.to_vec(),
        command: Some(Arc::new(|_| {
            Box::pin(async { anyhow::bail!("Fixture does not execute processes.") })
        })),
        ..Default::default()
    };
    assert!(!crate::hooks::support(&draft, &installation).available);
    installation.command_secrets = true;
    assert!(
        !crate::hooks::support(&draft, &installation).available,
        "A named-secret flag alone cannot install the native runner."
    );
    installation.native_command = Some(Arc::new(|_| {
        Box::pin(async { anyhow::bail!("Fixture does not execute native commands.") })
    }));
    assert!(crate::hooks::support(&draft, &installation).available);
}
