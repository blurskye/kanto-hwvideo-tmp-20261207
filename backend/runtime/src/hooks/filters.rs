use super::dispatch::HookEvent;
use anyhow::{ensure, Result};
use kanto_contracts::hooks::*;

pub(super) fn compile(patterns: &[String]) -> Result<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()?,
        );
    }
    Ok(builder.build()?)
}

pub(super) fn compile_commands(patterns: &[String]) -> Result<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(globset::Glob::new(pattern)?);
    }
    Ok(builder.build()?)
}

pub(super) fn compile_captured(draft: &HookDraft) -> Result<Option<globset::GlobSet>> {
    match compile(&draft.filter.file_globs) {
        Ok(globs) => Ok(Some(globs)),
        // Older captures can contain warning hooks that passed only syntax validation.
        Err(_) if draft.failure_policy == HookFailurePolicy::Warn => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn matches(
    draft: &HookDraft,
    globs: &globset::GlobSet,
    event: &HookEvent,
) -> Result<bool> {
    // A committed file edit is the one specialized after-tool event. Parent
    // emits ONE event ID, not both callbacks for the same registration.
    if draft.event != event.kind
        && !(draft.event == HookEventKind::AfterTool && event.kind == HookEventKind::AfterFileEdit)
    {
        return Ok(false);
    }
    if draft.event == HookEventKind::AfterTool
        && event.file.is_none()
        && matches!(
            draft.action,
            HookAction::Check {
                check: HookCheck::FileRevisionUnchanged
            }
        )
    {
        return Ok(false);
    }
    if !draft.filter.tool_kinds.is_empty()
        && !event
            .tool_kind
            .as_ref()
            .is_some_and(|tool| draft.filter.tool_kinds.contains(tool))
    {
        return Ok(false);
    }
    if !draft.filter.outcomes.is_empty()
        && !event
            .original_outcome
            .is_some_and(|outcome| draft.filter.outcomes.contains(&outcome))
    {
        return Ok(false);
    }
    if !draft.filter.command_patterns.is_empty() {
        let Some(command) = &event.command else {
            return Ok(false);
        };
        if !compile_commands(&draft.filter.command_patterns)?.is_match(command) {
            return Ok(false);
        }
    }
    if !globs.is_empty() {
        ensure!(event.file_targets_observable || draft.failure_policy != HookFailurePolicy::Required,
            "Required file-filter gate has unobservable targets. Reject engine/effect, never silently bypass.");
        let Some(target) = event
            .file_target
            .as_ref()
            .or_else(|| event.file.as_ref().map(|file| &file.target))
        else {
            return Ok(false);
        };
        if !globs.is_match(&target.path) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unobservable_required_targets_fail_closed_and_cancellation_is_distinct() {
        let draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
        let mut draft = draft;
        draft.filter.file_globs = vec!["**/*.rs".into()];
        let mut event = crate::hooks::tests::event(HookEventKind::BeforeTool);
        let globs = compile(&draft.filter.file_globs).unwrap();
        event.file_targets_observable = false;
        assert!(matches(&draft, &globs, &event).is_err());
        event.file_targets_observable = true;
        assert!(!matches(&draft, &globs, &event).unwrap());
        draft.event = HookEventKind::AfterTool;
        draft.failure_policy = HookFailurePolicy::Warn;
        draft.filter.file_globs.clear();
        let globs = compile(&[]).unwrap();
        draft.filter.outcomes = vec![HookOriginalOutcome::Failed];
        event.kind = HookEventKind::AfterTool;
        event.original_outcome = Some(HookOriginalOutcome::Cancelled);
        assert!(!matches(&draft, &globs, &event).unwrap());
    }
    #[test]
    fn before_tool_command_pattern_matches_the_full_shell_command() {
        let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeTool);
        draft.filter.command_patterns = vec!["git push*".into()];
        let mut event = crate::hooks::tests::event(HookEventKind::BeforeTool);
        let globs = compile(&[]).unwrap();
        for (command, expected) in [
            ("git push origin topic/part", true),
            ("git status", false),
            ("echo git push", false),
        ] {
            event.command = Some(command.into());
            assert_eq!(
                matches(&draft, &globs, &event).unwrap(),
                expected,
                "{command}"
            );
        }
        event.command = None;
        assert!(!matches(&draft, &globs, &event).unwrap());
    }

    #[test]
    fn after_edit_is_a_specialization_not_a_second_registration() {
        let mut draft = crate::hooks::tests::draft(HookEventKind::AfterTool);
        draft.failure_policy = HookFailurePolicy::Warn;
        let event = crate::hooks::tests::event(HookEventKind::AfterFileEdit);
        let globs = compile(&[]).unwrap();
        assert!(matches(&draft, &globs, &event).unwrap());
    }
}
