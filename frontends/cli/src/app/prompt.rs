//! Prepare prompt intent and submit one original run without retrying it.

use super::{
    original,
    run_output::{consume_run, Answers},
    PromptOptions, StartedPrompt,
};
use crate::connection::{self, Session, Target};
use kanto_client::{conversations::ConversationConnection, projects::ProjectConnection};
use kanto_contracts::{
    conversations::{
        sessions::DefaultRuntimeSelection,
        transcript::{TranscriptRequest, PAGE_SIZE},
    },
    providers::ThinkingVariant,
    runs::{AgentChatIntent, AgentRunMode},
};
use std::io::Write;

pub(super) async fn run_prompt(
    session: &Session,
    target: &Target,
    options: PromptOptions,
    output: &mut impl Write,
    error: &mut impl Write,
    answers: Option<Answers<'_>>,
) -> anyhow::Result<()> {
    let started = submit_prompt(session, options, error).await?;
    consume_run(
        session,
        target,
        &started.run_id,
        started.chat_id,
        started.json,
        answers,
        output,
        error,
    )
    .await
}
/// Prepare and durably submit one run without consuming its event stream.
/// Separated from [`consume_run`] so callers that own additional commands (the
/// goal setter) can distinguish a rejected submission from a settled failure.
pub(super) async fn submit_prompt(
    session: &Session,
    mut options: PromptOptions,
    error: &mut impl Write,
) -> anyhow::Result<StartedPrompt> {
    // Opaque identity failure stops before preference/upload/admission effects.
    let reference = original::new_reference(session)?;
    let access = crate::access::NextRunAccess {
        chat_id: options.chat_id,
        requested: options.access,
    };
    anyhow::ensure!(
        access.chat_id >= 0,
        kanto_client::connection::ClientError::InvalidRequest
    );
    let saved = if access.chat_id > 0 {
        session
            .connection()
            .load_chat_runtime(access.chat_id)
            .await
            .map_err(|e| anyhow::anyhow!("Couldn't load chat settings: {e}. Nothing was sent."))?
    } else {
        None
    };
    let access_scope = access.resolve(saved.as_ref().and_then(|row| row.access_scope));
    let (selection, worktree) = match saved {
        Some(saved) => (
            Some(DefaultRuntimeSelection {
                agent_id: saved.agent_id,
                provider_id: saved.provider_id,
                model_id: saved.model_id,
                thinking_variant: saved.thinking_variant,
                model_selection: saved.model_selection,
            }),
            saved.worktree,
        ),
        None => (session.connection().load_default_runtime().await?, None),
    };
    // An existing chat keeps the project it is bound to; only a new chat gets the
    // selected or invocation directory.
    let project_directory = if options.chat_id == 0 {
        Some(connection::project_for_run(session).await?)
    } else {
        None
    };
    let files = std::mem::take(&mut options.files);
    let json = options.json;
    let mut request = prompt_intent(options, project_directory, selection, vec![], access_scope)?;
    request.worktree = worktree;
    if let (Some(provider), Some(account), Some(model)) = (
        &request.preferred_provider_id,
        &request.preferred_account_id,
        &request.preferred_model_id,
    ) {
        use kanto_client::providers::ProviderCatalogConnection;
        let catalog = session
            .connection()
            .list_provider_models(provider.clone(), account.clone())
            .await?;
        if let Some(notice) = catalog
            .models
            .iter()
            .find(|m| &m.id == model)
            .and_then(|m| m.selection_notice.as_deref())
        {
            writeln!(error, "{}", super::run_output::one_line(notice, usize::MAX))?;
        }
    }
    if !files.is_empty() {
        // A continuation's files go to the chat's project, where its run is admitted.
        let chat_id = (request.chat_id > 0).then_some(request.chat_id);
        let upload_project = match chat_id {
            Some(chat_id) => chat_project_directory(session, chat_id).await?,
            None => request.project_directory_id.clone().unwrap_or_default(),
        };
        writeln!(error, "Attached files are sent to the model provider.")?;
        request.attachment_ids =
            crate::attachments::upload(session, upload_project, chat_id, files)
                .await?
                .into_iter()
                .map(|attachment| attachment.file.id)
                .collect();
    }
    let submitted = kanto_contracts::runs::submissions::SubmitComposerRun {
        reference,
        intent: request,
        composer_draft: None,
    };
    // Keep exact intent/attachments/access/default capture until original ACK or
    // bounded read reconciliation. Never substitute active/latest chat lookup.
    let admission =
        original::submit_once(session, &submitted)
            .await
            .map_err(|error| match error {
                original::SubmitError::Refused(error) => anyhow::Error::from(error),
                original::SubmitError::Unconfirmed(error) => {
                    original::Unconfirmed::new(session.clone(), submitted.clone(), json, error)
                        .into()
                }
            })?;
    if admission.startup == kanto_contracts::runs::submissions::ComposerStartup::BoundaryFailed {
        writeln!(
            error,
            "kanto: the run was accepted but didn't start. Checking on it."
        )?;
    }
    Ok(StartedPrompt {
        run_id: admission.receipt.run.run_id,
        chat_id: admission.receipt.run.chat_id,
        json,
    })
}

/// Resolve the chat's saved project or private scratch workspace through the runtime owner.
async fn chat_project_directory(session: &Session, chat_id: i64) -> anyhow::Result<String> {
    let page = session
        .connection()
        .transcript_page(TranscriptRequest {
            chat_id,
            before: None,
            through: i64::MAX,
            limit: PAGE_SIZE,
        })
        .await?;
    if let Some(directory) = page.project.and_then(|project| project.directory) {
        return Ok(directory.id);
    }
    let workspace = session.connection().chat_workspace(chat_id).await?;
    let workspace = match workspace {
        Some(workspace) => workspace,
        None => {
            session
                .connection()
                .prepare_chat_workspace(kanto_contracts::projects::PrepareChatWorkspace {
                    chat_id,
                    operation_id: kanto_platform::request_identity::opaque_request_id()?,
                })
                .await?
        }
    };
    Ok(workspace.directory_id)
}
fn prompt_intent(
    options: PromptOptions,
    project_directory: Option<String>,
    selection: Option<DefaultRuntimeSelection>,
    attachment_ids: Vec<String>,
    access_scope: kanto_contracts::runs::access::AccessScope,
) -> anyhow::Result<AgentChatIntent> {
    let new_chat = options.chat_id <= 0;
    let explicit_agent = options.agent.is_some();
    let (prompt, mode) = match kanto_contracts::plan_command::parse(&options.prompt) {
        Some(prompt) if !prompt.trim().is_empty() => (prompt.to_owned(), AgentRunMode::Plan),
        Some(_) => anyhow::bail!("/plan requires a request."),
        None => (options.prompt, AgentRunMode::Build),
    };
    let mut request = AgentChatIntent {
        model_selection: None,
        project_directory_id: project_directory,
        preferred_account_id: options.account,
        chat_id: options.chat_id,
        bot_id: None,
        mode,
        access_scope,
        prompt,
        agent_id: options.agent,
        preferred_provider_id: options.provider,
        preferred_model_id: options.model,
        thinking_variant: options.thinking,
        speed_variant: None,
        attachment_ids,
        worktree: None,
        codemode: Some(options.codemode),
    };
    kanto_frontend_shared::commands::model_selection::apply_defaults(
        &mut request,
        selection.as_ref(),
    );
    if new_chat && !explicit_agent && request.thinking_variant.is_none() {
        request.thinking_variant = Some(ThinkingVariant::Default);
    }
    Ok(request)
}

#[cfg(test)]
mod tests;
