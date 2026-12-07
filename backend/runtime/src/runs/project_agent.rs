//! Bot messages to a project’s agent, in a new chat and the bot’s copy.
use super::{children::Delegate, context::AdmittedRunRequest};
use anyhow::{ensure, Context};
use kanto_contracts::{
    bots::{Bot, BotAskAnswer, BotScope},
    providers::wire::{ToolCall, ToolDefinition},
    runs::access::AccessScope,
};
use serde::Deserialize;
use serde_json::json;

use crate::storage::db::{
    queries::{projects, runs::original_authority},
    Transaction,
};

pub(crate) const NAME: &str = "message_project_agent";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    project_id: String,
    message: String,
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct ProjectAgentDelegation<'a> {
    project: &'a str,
    made: bool,
}

fn permission(bot: &Bot) -> Option<BotScope> {
    bot.ask_first
        .contains(&BotScope::Messages)
        .then_some(BotScope::Messages)
}

pub(crate) fn definition() -> ToolDefinition {
    crate::tools::registry::tool(
        NAME,
        "Message the main agent in a new chat in a granted project. The agent can edit the bot's copy and reports back.",
        json!({"type":"object","additionalProperties":false,"properties":{
            "project_id":{"type":"string","minLength":1,"maxLength":256},
            "message":{"type":"string","minLength":1,"maxLength":16384}
        },"required":["project_id","message"]}),
    )
}

pub(crate) async fn send(
    context: &super::coordinator::RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    chat: i64,
    depth: i64,
    call: &ToolCall,
) -> anyhow::Result<super::children::Delegated> {
    use super::{bot_asks, children};
    let Input {
        project_id,
        message,
    } = serde_json::from_value(call.arguments.clone())?;
    ensure!(
        super::admission::valid_selection_id(&project_id),
        "Choose a registered project from project_list."
    );
    ensure!(
        !message.trim().is_empty() && message.len() <= 16384,
        "Message must contain 1–16384 bytes."
    );
    children::child_run_depth(depth)?;
    let mut bot = bot_asks::current_bot(context.database, request)
        .await?
        .context("Only bots can message a project agent.")?;
    ensure!(
        crate::policy::access::captured(request)?.permits_child(AccessScope::WorkspaceWrite),
        "A read-only chat cannot start writable project work."
    );
    let owner = request
        .execution_principal()
        .context("Missing project-message owner.")?;
    let mut made = access_now(context.database, owner, &bot, &project_id).await?;
    if made.is_none() {
        // A project the bot hasn't been given: ask for it and wait.
        use crate::bots::{project_tools::Selection, requests};
        let project = requests::named(
            context.database,
            owner,
            &bot,
            &Selection::DirectoryId(&project_id),
        )
        .await?
        .context("This bot has no grant for that project.")?;
        if let Err(refused) = requests::ask(
            context.database,
            &context.handles,
            request,
            run,
            &call.id,
            &project,
        )
        .await?
        {
            anyhow::bail!(refused);
        }
        bot = crate::storage::db::queries::bots::by_id(context.database, owner, &bot.id)
            .await?
            .context("Bot no longer exists.")?;
        made = access_now(context.database, owner, &bot, &project_id).await?;
    }
    let made = made.context("This bot has no grant for that project.")?;
    if let Some(scope) = permission(&bot) {
        let answer = bot_asks::ask(
            context.database,
            &context.handles,
            request,
            run,
            Some(&call.id),
            scope,
            format!("Message the agent for granted project {project_id}"),
            Some((
                super::coordinator::utf8_prefix(message.as_str(), 4096),
                message.len() > 4096,
            )),
        )
        .await?;
        ensure!(
            answer == BotAskAnswer::Allowed,
            "The project message was not allowed."
        );
    }
    children::delegate_with_tool_call(
        context,
        run,
        chat,
        depth,
        Delegate::ProjectAgent(ProjectAgentDelegation {
            project: &project_id,
            made,
        }),
        &message,
        true,
        false,
        None,
        Some(&call.id),
    )
    .await
}

impl ProjectAgentDelegation<'_> {
    pub(crate) async fn require_in(
        self,
        tx: &mut crate::storage::db::Transaction<'_>,
        parent: &AdmittedRunRequest,
        run: &str,
        call: Option<&str>,
    ) -> anyhow::Result<()> {
        let call = call
            .filter(|id| !id.is_empty())
            .context("Project message has no recorded tool call.")?;
        let principal = parent
            .execution_principal()
            .context("Bot has no execution owner.")?;
        let bot = parent
            .bot_id()
            .context("Only bots can message a project agent.")?;
        self.require_grant_in(tx, principal, bot, run, call).await
    }

    async fn require_grant_in(
        self,
        tx: &mut crate::storage::db::Transaction<'_>,
        principal: &str,
        bot: &str,
        run: &str,
        call: &str,
    ) -> anyhow::Result<()> {
        use crate::storage::db::queries::{bots, runs::bot_asks};
        let bot = bots::by_id_in(tx, principal, bot)
            .await?
            .context("Bot no longer exists.")?;
        ensure!(
            current_grant_in(tx, principal, &bot, self.project, self.made).await?,
            "The project message grant changed."
        );
        if let Some(scope) = permission(&bot) {
            ensure!(
                bot_asks::find_in(tx, run, Some(call), &scope)
                    .await?
                    .and_then(|ask| ask.answer)
                    == Some(BotAskAnswer::Allowed),
                "The current bot grant requires approval for this message."
            );
        }
        Ok(())
    }
}

async fn access_now(
    database: &crate::storage::db::Database,
    owner: &str,
    bot: &Bot,
    project: &str,
) -> anyhow::Result<Option<bool>> {
    let mut tx = database.transaction().await?;
    project_access_in(&mut tx, owner, bot, project).await
}

async fn project_access_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: &Bot,
    project: &str,
) -> anyhow::Result<Option<bool>> {
    if projects::visible_workspace_in(tx, owner, Some(project), None)
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let made = projects::bot_made_directories(tx, owner, &bot.id)
        .await?
        .binary_search_by(|id| id.as_str().cmp(project))
        .is_ok();
    Ok((made || bot.projects.reaches(project)).then_some(made))
}

pub(crate) async fn current_grant_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    bot: &Bot,
    project: &str,
    made: bool,
) -> anyhow::Result<bool> {
    Ok(project_access_in(tx, owner, bot, project).await? == Some(made))
}

impl ProjectAgentDelegation<'_> {
    pub(crate) fn matches_child(
        self,
        parent: &AdmittedRunRequest,
        child: &AdmittedRunRequest,
    ) -> bool {
        parent.bot_id().is_some()
            && parent.bot_id() == child.bot_id()
            && parent.connector_delegation.is_none()
            && child.connector_delegation.is_none()
            && parent.execution_principal().is_some()
            && parent.execution_principal() == child.execution_principal()
            && parent.mode != kanto_contracts::runs::AgentRunMode::Plan
            && parent
                .access_scope()
                .is_some_and(|scope| scope.permits_child(AccessScope::WorkspaceWrite))
            && child.access_scope() == Some(AccessScope::WorkspaceWrite)
            && child.project_directory_id() == Some(self.project)
            && child.project_message_grant == Some(self.made)
            && child.worktree.is_none()
            && child.secret_names.is_empty()
    }

    #[cfg(unix)]
    pub(super) async fn prepare(
        self,
        context: &super::coordinator::RunContext<'_>,
        parent: &AdmittedRunRequest,
        run: &str,
        call: Option<&str>,
        message: &str,
    ) -> anyhow::Result<AdmittedRunRequest> {
        let user = parent
            .execution_principal()
            .context("Missing project-message owner.")?;
        let bot = super::bot_asks::current_bot(context.database, parent)
            .await?
            .context("Bot is unavailable.")?;
        {
            let mut tx = context.database.transaction().await?;
            ensure!(
                current_grant_in(&mut tx, user, &bot, self.project, self.made).await?,
                "The project message grant changed."
            );
        }
        let principal = crate::bots::grants::principal_of(context.database, user).await?;
        let projects = crate::projects::Projects::new(context.database.clone());
        let registered = projects
            .list(&principal)
            .await?
            .into_iter()
            .find(|entry| entry.id == self.project)
            .context("The granted project is unavailable.")?;
        let (path, directory) = if self.made {
            (
                std::path::PathBuf::from(&registered.path),
                projects.open_frozen(user, self.project).await?,
            )
        } else {
            if crate::bots::grants::open_recorded_copy(context.database, &bot.id, self.project)
                .await?
                .is_none()
            {
                // Creating a Git worktree can execute repository-configured programs;
                // the message grant grants writes in the copy, not host execution.
                crate::policy::access::require_run_effect(
                    parent,
                    crate::policy::access::Effect::HostCommand,
                )?;
                let call = call
                    .filter(|id| !id.is_empty())
                    .context("Project message has no recorded tool call.")?;
                let authority = self.copy_authority(context, user, &bot.id, run, call);
                crate::bots::grants::start_copy_for_message(
                    context.database,
                    &context.data_dir,
                    user,
                    &bot,
                    &registered,
                    &authority,
                )
                .await?;
            }
            crate::bots::grants::open_recorded_copy(context.database, &bot.id, self.project)
                .await?
                .context("This project's private copy isn't available.")?
        };
        let mut locations = crate::skills::Locations::current(&context.data_dir, None);
        locations.project = Some(path.clone());
        locations.opened_project =
            Some(crate::skills::files::Root::from_directory(path, directory));
        let disabled =
            crate::storage::db::queries::skills::disabled_skills(context.database).await?;
        let scrub = crate::credentials::scrub::Scrubber::load(context.database).await?;
        let project_context = tokio::task::spawn_blocking(move || {
            crate::instructions::project_context_scrubbed(
                &locations,
                locations.project.as_deref(),
                &disabled,
                96 * 1024,
                &scrub,
            )
        })
        .await?;
        // Only borrow the parent's provider/budget context. Don't hand the
        // recipient the lead's checkout, voice call, attachments, or goal.
        let mut scoped = parent.clone();
        scoped.project_directory_id = Some(self.project.into());
        scoped.project_context = project_context;
        scoped.access_scope = Some(AccessScope::WorkspaceWrite);
        scoped.worktree = None;
        scoped.voice_call = None;
        scoped.voice_input = None;
        scoped.attachments.clear();
        scoped.attachment_ids.clear();
        scoped.secret_names.clear();
        scoped.goal = None;
        scoped.tool_accounts.clear();
        let main = profile(&scoped)?;
        let mut child = Box::pin(super::admission::prepare_worker(
            context.database,
            &context.data_dir,
            &context.credential_store,
            &context.credentials,
            &context.handles,
            &scoped,
            main,
            message,
        ))
        .await?;
        child.project_message_grant = Some(self.made);
        child.allowed_tools = Some(
            child
                .allowed_tools
                .take()
                .unwrap_or_default()
                .into_iter()
                .filter(|name| {
                    matches!(
                        name.as_str(),
                        "glob" | "grep" | "file_read" | "file_patch" | "file_write"
                    )
                })
                .collect(),
        );
        Ok(child)
    }

    #[cfg(unix)]
    fn copy_authority(
        self,
        context: &super::coordinator::RunContext<'_>,
        owner: &str,
        bot: &str,
        run: &str,
        call: &str,
    ) -> crate::projects::effect::LiveAuthority {
        use crate::storage::db::queries::runs::{lifecycle, original_authority};
        use std::sync::Arc;

        let database = context.database.clone();
        let lifecycle = context.handles.lifecycle.clone();
        let inherited = crate::tools::dispatch::current_effect_authority();
        let project = self.project.to_owned();
        let made = self.made;
        let owner = owner.to_owned();
        let bot = bot.to_owned();
        let run = run.to_owned();
        let call = call.to_owned();

        Arc::new(move || {
            let (database, lifecycle, inherited) =
                (database.clone(), lifecycle.clone(), inherited.clone());
            let (project, owner, bot, run, call) = (
                project.clone(),
                owner.clone(),
                bot.clone(),
                run.clone(),
                call.clone(),
            );
            Box::pin(async move {
                if let Some(gate) = inherited {
                    gate().await?;
                }
                ensure!(
                    !lifecycle.is_stopping(),
                    "Runtime stopped before preparing the project copy."
                );
                let mut tx = database.transaction().await?;
                original_authority::require_current_local_in(&mut tx, &run).await?;
                ensure!(
                    lifecycle::running_in(&mut tx, &run).await?,
                    "The messaging bot run stopped."
                );
                ProjectAgentDelegation {
                    project: &project,
                    made,
                }
                .require_grant_in(&mut tx, &owner, &bot, &run, &call)
                .await?;
                tx.commit().await?;
                ensure!(
                    !lifecycle.is_stopping(),
                    "Runtime stopped before preparing the project copy."
                );
                Ok(())
            })
        })
    }
}

pub(crate) fn profile(
    parent: &AdmittedRunRequest,
) -> anyhow::Result<&kanto_contracts::configuration::StoredAgent> {
    let config = parent
        .configuration
        .as_ref()
        .context("Missing saved agent configuration.")?;
    let id = kanto_contracts::configuration::default_main_agent_id(
        config
            .agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
    )
    .context("Set up a main agent before messaging it.")?;
    config
        .agents
        .iter()
        .find(|agent| agent.id == id)
        .context("Main agent is unavailable.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::bots::{BotProjects, ProjectGrant};

    fn snapshot(project: &str) -> AdmittedRunRequest {
        let intent = serde_json::from_value(serde_json::json!({
            "workspace_id": project,
            "access_scope": "workspace_write",
            "bot_id": "bot",
            "prompt": "Review the README"
        }))
        .unwrap();
        let mut request = AdmittedRunRequest::from_intent(intent);
        request.execution_principal = Some("owner".into());
        request
    }

    #[test]
    fn only_the_sealed_message_can_cross_into_its_exact_writable_target() {
        let mut parent = snapshot("source");
        let mut child = snapshot("target");
        let target = ProjectAgentDelegation {
            project: "target",
            made: false,
        };

        assert!(crate::policy::access::require_child(&parent, &child).is_err());
        assert!(!target.matches_child(&parent, &child));
        child.project_message_grant = Some(false);
        assert!(target.matches_child(&parent, &child));

        child.project_message_grant = Some(true);
        assert!(!target.matches_child(&parent, &child));
        child.project_message_grant = Some(false);
        child.secret_names.push("source-only".into());
        assert!(!target.matches_child(&parent, &child));
        child.secret_names.clear();
        parent.access_scope = Some(AccessScope::ReadOnly);
        assert!(!target.matches_child(&parent, &child));
    }

    #[test]
    fn only_the_message_scope_can_require_a_project_message_approval() {
        let mut bot: Bot = serde_json::from_value(json!({
            "id":"bot", "name":"Bot", "icon":"", "instructions":"", "provider":"",
            "model":"", "thinking_variant":"Medium", "created_at":1
        }))
        .unwrap();
        bot.projects = BotProjects::chosen(vec![ProjectGrant::new("one".into())]);
        assert_eq!(permission(&bot), None);
        bot.ask_first.push(BotScope::Messages);
        assert_eq!(permission(&bot), Some(BotScope::Messages));
    }

    #[test]
    fn a_project_message_cannot_select_an_owner_chat() {
        assert!(serde_json::from_value::<Input>(json!({
            "project_id":"one", "message":"work", "chat_id":7
        }))
        .is_err());
    }
}
