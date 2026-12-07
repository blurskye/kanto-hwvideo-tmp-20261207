//! Exact project-effect hooks. Prechecks run BEFORE the original lease so
//! commands do not recursively contend on that lease. Final eligibility plus
//! target CAS lives inside the original owned publication, never a second writer.
use super::*;
use crate::hooks::native::{self, NativeEffectPermit, NativeHooks};
use crate::projects::editor::snapshot;
use anyhow::{ensure, Result};
use kanto_contracts::{
    hooks::{HookEventKind, HookOriginalOutcome},
    projects::editor::FileTarget,
    tools::project::{FileChange, FileChangeKind},
};

struct CapturedFile {
    target: FileTarget,
    before: Option<String>,
    observed: bool,
}
pub(super) struct FileGate {
    hooks: NativeHooks,
    files: Vec<CapturedFile>,
    permits: Vec<NativeEffectPermit>,
    run: String,
    call: ToolCall,
}
pub(super) async fn before_files(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    paths: Vec<String>,
) -> Result<Option<FileGate>> {
    let hooks = native::captured(database, handles, request, run).await?;
    let Some(hooks) = hooks.filter(|hooks| hooks.observes_tool(&call.name)) else {
        return Ok(None);
    };
    ensure!(
        !paths.is_empty() && paths.len() <= 32,
        "Hook exact file targets exceed the existing edit bound."
    );
    let project = crate::projects::lease::selected_id()?
        .ok_or_else(|| anyhow::anyhow!("Hook file target requires frozen project."))?;
    let mut files = Vec::new();
    let mut permits = Vec::new();
    let mut unique = std::collections::HashSet::new();
    for path in paths {
        let path = crate::projects::Directory::writable_path(&path)?;
        if !unique.insert(path.clone()) {
            continue;
        }
        let target = FileTarget {
            project_directory_id: project.clone(),
            path: path.clone(),
        };
        if !hooks.observes_event(HookEventKind::BeforeTool) {
            files.push(CapturedFile {
                target,
                before: None,
                observed: false,
            });
            continue;
        }
        // An unavailable textual snapshot must not let a warning-only
        // registration prevent the original owner from executing. Required
        // revision checks refuse missing input, and required CAS refuses it at
        // publication; no unreadable bytes are invented as a real snapshot.
        let (before, observed) = match file_operation(move |dir| dir.read_optional(&path)).await {
            Ok(before) => (before, true),
            Err(_) => (None, false),
        };
        let file = before
            .clone()
            .map(|content| snapshot(target.clone(), content));
        let mut event = native::event(
            run,
            HookEventKind::BeforeTool,
            &call.id,
            Some(&call.name),
            Some(target.clone()),
            file,
            true,
            None,
        );
        event.file_absent = observed && before.is_none();
        let permit = hooks.gate(native::fingerprint_event(event, call)?).await?;
        files.push(CapturedFile {
            target,
            before,
            observed,
        });
        permits.push(permit);
    }
    Ok(Some(FileGate {
        hooks,
        files,
        permits,
        run: run.into(),
        call: call.clone(),
    }))
}
impl FileGate {
    pub(super) async fn recheck(&self) -> Result<()> {
        for permit in &self.permits {
            permit.recheck().await?;
        }
        Ok(())
    }
    /// This is a check in the EXISTING bounded owned mutator, not another lease
    /// or scheduler. The caller's abort cannot detach publication from its run
    /// claim. Live permit checks are part of RunFileAuthority BEFORE begin;
    /// only the original synchronous target CAS remains in begun publication.
    pub(super) fn check_locked(&self, directory: &crate::projects::Directory) -> Result<()> {
        if !self.permits.iter().any(NativeEffectPermit::required) {
            return Ok(());
        }
        for file in &self.files {
            ensure!(
                file.observed,
                "Required exact file snapshot is unavailable; no original publication."
            );
            ensure!(
                directory.read_optional(&file.target.path)? == file.before,
                "Exact file target changed while required hooks ran; no original edit published."
            );
        }
        Ok(())
    }
    pub(super) async fn after(&self, applied: &[FileChange], outcome: HookOriginalOutcome) {
        for file in &self.files {
            let published = applied
                .iter()
                .find(|change| change.path == file.target.path);
            let (kind, captured, file_outcome) = match published {
                Some(change) => (
                    HookEventKind::AfterFileEdit,
                    (change.kind != FileChangeKind::Deleted)
                        .then(|| snapshot(file.target.clone(), change.after.clone())),
                    HookOriginalOutcome::Succeeded,
                ),
                None => (HookEventKind::AfterTool, None, outcome),
            };
            let _ = self
                .hooks
                .observe(native::event(
                    &self.run,
                    kind,
                    &self.call.id,
                    Some(&self.call.name),
                    Some(file.target.clone()),
                    captured,
                    true,
                    Some(file_outcome),
                ))
                .await;
        }
    }
}

pub(super) async fn before_command(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
) -> Result<Option<(NativeHooks, NativeEffectPermit)>> {
    let hooks = native::captured(database, handles, request, run).await?;
    let Some(hooks) = hooks.filter(|hooks| hooks.observes_tool(&call.name)) else {
        return Ok(None);
    };
    let permit = hooks
        .gate(native::fingerprint_event(
            native::event(
                run,
                HookEventKind::BeforeTool,
                &call.id,
                Some(&call.name),
                None,
                None,
                false,
                None,
            ),
            call,
        )?)
        .await?;
    Ok(Some((hooks, permit)))
}

/// No successful project-owner post callback ran on this error branch. Join/
/// publication errors can leave effects uncertain, so never invent a failed
/// physical outcome merely from `ok == false`. Native cancellation stays distinct.
pub(super) async fn after_failure(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    error: &anyhow::Error,
) {
    if let Ok(Some(hooks)) = native::captured(database, handles, request, run).await {
        let paths = match call.name.as_str() {
            "file_write" => call
                .arguments
                .get("path")
                .and_then(serde_json::Value::as_str)
                .map(|p| vec![p.to_owned()])
                .unwrap_or_default(),
            "file_patch" => serde_json::from_value::<EditFiles>(call.arguments.clone())
                .ok()
                .and_then(|edit| crate::projects::edits::patch::parse(&edit.patch).ok())
                .map(|ops| crate::projects::edits::patch::paths(&ops))
                .unwrap_or_default(),
            "lsp" => code_tools::rename_input(call).into_iter().collect(),
            _ => vec![],
        };
        observe_after_tool(&hooks, request, run, call, paths, failure_outcome(error)).await;
    }
}

async fn observe_after_tool(
    hooks: &NativeHooks,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    paths: Vec<String>,
    outcome: HookOriginalOutcome,
) {
    let mut targets = std::collections::BTreeSet::new();
    if let Some(project) = request.project_directory_id.as_ref() {
        for path in paths {
            let Ok(path) = crate::projects::Directory::writable_path(&path) else {
                continue;
            };
            let target = FileTarget {
                project_directory_id: project.clone(),
                path,
            };
            if target.valid() && targets.insert(target.path.clone()) {
                let _ = hooks
                    .observe(native::event(
                        run,
                        HookEventKind::AfterTool,
                        &call.id,
                        Some(&call.name),
                        Some(target),
                        None,
                        true,
                        Some(outcome),
                    ))
                    .await;
            }
        }
    }
    if !targets.is_empty() {
        return;
    }
    let _ = hooks
        .observe(native::event(
            run,
            HookEventKind::AfterTool,
            &call.id,
            Some(&call.name),
            None,
            None,
            false,
            Some(outcome),
        ))
        .await;
}

pub(super) async fn after_rename_without_edits(
    database: &Database,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    run: &str,
    call: &ToolCall,
    path: String,
    outcome: HookOriginalOutcome,
) {
    if let Ok(Some(hooks)) = native::captured(database, handles, request, run).await {
        observe_after_tool(&hooks, request, run, call, vec![path], outcome).await;
    }
}
fn failure_outcome(error: &anyhow::Error) -> HookOriginalOutcome {
    if error
        .downcast_ref::<crate::runs::cancellation::RunCancelled>()
        .is_some()
    {
        HookOriginalOutcome::Cancelled
    } else if error.downcast_ref::<serde_json::Error>().is_some() {
        HookOriginalOutcome::Failed
    } else {
        HookOriginalOutcome::Unknown
    }
}
/// A background command that could not run or settle still ends its call.
pub(super) async fn after_command_failure(
    gate: &Option<(NativeHooks, NativeEffectPermit)>,
    run: &str,
    call: &ToolCall,
    error: &anyhow::Error,
) {
    if let Some((hooks, _)) = gate {
        let _ = hooks
            .observe(native::event(
                run,
                HookEventKind::AfterTool,
                &call.id,
                Some(&call.name),
                None,
                None,
                false,
                Some(failure_outcome(error)),
            ))
            .await;
    }
}
pub(super) async fn after_command(
    gate: &Option<(NativeHooks, NativeEffectPermit)>,
    run: &str,
    call: &ToolCall,
    result: &ProjectToolResult,
) {
    if let Some((hooks, _)) = gate {
        let _ = hooks
            .observe(native::event(
                run,
                HookEventKind::AfterTool,
                &call.id,
                Some(&call.name),
                None,
                None,
                false,
                Some(super::hook_outcome(result)),
            ))
            .await;
    }
}
