//! Authorization, ordering and lifecycle of library prompts and local stacks.
use super::service;
use crate::identity::caller::AuthenticatedCaller;
use crate::storage::db::{queries, Transaction};
use kanto_contracts::configuration::Configuration;
use kanto_contracts::prompts::*;
use std::collections::BTreeSet;

#[derive(Debug)]
pub enum Failure {
    Forbidden,
    Missing,
    Conflict,
    Invalid,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Forbidden => "Prompts require a machine administrator.",
            Self::Missing => "Couldn't find that prompt or stack.",
            Self::Conflict => "Prompt edits conflict with newer settings.",
            Self::Invalid => "Couldn't save invalid prompts.",
        })
    }
}

impl std::error::Error for Failure {}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.chars().any(char::is_control)
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

pub(crate) fn valid(state: &PromptSettings) -> bool {
    let mut ids = BTreeSet::new();
    let library_ok = state.library.len() <= 512
        && state.library.iter().all(|p| {
            valid_id(&p.id)
                && ids.insert(p.id.as_str())
                && valid_name(&p.name)
                && p.body.len() <= MAX_PROMPT_BODY_BYTES
                && p.created_at >= 0
                && p.everyone.len() == p.everyone.iter().collect::<BTreeSet<_>>().len()
        });
    library_ok
        && state
            .agents
            .iter()
            .chain(&state.bots)
            .all(|(id, stack)| valid_id(id) && valid_stack(state, stack))
}

fn valid_stack(state: &PromptSettings, stack: &PromptStack) -> bool {
    let mut ids = BTreeSet::new();
    stack.remind_every <= 1000
        && stack.blocks.len() <= 2048
        && stack.blocks.iter().all(|block| {
            let local_id =
                valid_id(&block.id) && block.id != "own" && !block.id.starts_with("inherit:");
            let valid_from = |from: &Option<String>| from.as_deref().is_none_or(valid_name);
            ids.insert(block.id.as_str())
                && match &block.content {
                    BlockContent::Own => block.id == "own",
                    BlockContent::Text { name, body, from } => {
                        local_id
                            && valid_name(name)
                            && body.len() <= MAX_PROMPT_BODY_BYTES
                            && valid_from(from)
                    }
                    BlockContent::Linked { prompt_id } => {
                        local_id && state.library_prompt(prompt_id).is_some()
                    }
                    BlockContent::Copy {
                        prompt_id,
                        body,
                        from,
                    } => {
                        local_id
                            && state.library_prompt(prompt_id).is_some()
                            && body.len() <= MAX_PROMPT_BODY_BYTES
                            && valid_from(from)
                    }
                    BlockContent::Inherited {
                        prompt_id,
                        assigned_part,
                    } => {
                        block.id == PromptBlock::inherited_id(prompt_id, *assigned_part)
                            && state
                                .library_prompt(prompt_id)
                                .is_some_and(|p| p.everyone.contains(assigned_part))
                    }
                }
        })
}

pub fn effective_stack(state: &PromptSettings, owner: &StackOwner) -> PromptStack {
    let mut stack = state.stack(owner).cloned().unwrap_or_default();
    stack.blocks.sort_by_key(|block| block.part);
    for part in [PromptKind::System, PromptKind::Reminder] {
        let mut missing = Vec::new();
        for prompt in state.library.iter().filter(|p| p.everyone.contains(&part)) {
            let id = PromptBlock::inherited_id(&prompt.id, part);
            if !stack.blocks.iter().any(|block| block.id == id) {
                missing.push(PromptBlock {
                    id,
                    part,
                    on: true,
                    content: BlockContent::Inherited {
                        prompt_id: prompt.id.clone(),
                        assigned_part: part,
                    },
                });
            }
        }
        let start = stack.blocks.partition_point(|block| block.part < part);
        stack.blocks.splice(start..start, missing);
    }
    if !stack
        .blocks
        .iter()
        .any(|block| matches!(block.content, BlockContent::Own))
    {
        let end = stack
            .blocks
            .partition_point(|block| block.part == PromptKind::System);
        stack.blocks.insert(
            end,
            PromptBlock {
                id: "own".into(),
                part: PromptKind::System,
                on: true,
                content: BlockContent::Own,
            },
        );
    }
    stack
}

pub(crate) fn assemble(
    state: &PromptSettings,
    owner: &StackOwner,
    own: &str,
) -> anyhow::Result<AssembledPromptStack> {
    let stack = effective_stack(state, owner);
    let mut output = AssembledPromptStack {
        system: String::new(),
        reminder: String::new(),
        reminder_prompt_names: Vec::new(),
        remind_every: stack.remind_every,
        memory: None,
    };
    anyhow::ensure!(output.remind_every <= 1000, Failure::Invalid);
    let mut sent = BTreeSet::new();
    for block in stack.blocks.iter().filter(|block| block.on) {
        if block.part == PromptKind::Reminder && stack.remind_every == 0 {
            continue;
        }
        let (body, name) = match &block.content {
            BlockContent::Own => (own, "Instructions"),
            BlockContent::Text { body, name, .. } => (body.as_str(), name.as_str()),
            BlockContent::Copy {
                body, prompt_id, ..
            } => (
                body.as_str(),
                state
                    .library_prompt(prompt_id)
                    .map_or("Copied prompt", |p| p.name.as_str()),
            ),
            BlockContent::Linked { prompt_id } | BlockContent::Inherited { prompt_id, .. } => {
                if !sent.insert((block.part, prompt_id)) {
                    continue;
                }
                let prompt = state.library_prompt(prompt_id).ok_or(Failure::Missing)?;
                (prompt.body.as_str(), prompt.name.as_str())
            }
        };
        if body.trim().is_empty() {
            continue;
        }
        let part = match block.part {
            PromptKind::System => &mut output.system,
            PromptKind::Reminder => {
                output.reminder_prompt_names.push(name.to_owned());
                &mut output.reminder
            }
        };
        let separator = if part.is_empty() { "" } else { "\n\n" };
        anyhow::ensure!(
            part.len() + separator.len() + body.len() <= MAX_PROMPT_BODY_BYTES,
            Failure::Invalid
        );
        part.push_str(separator);
        part.push_str(body);
    }
    Ok(output)
}

pub async fn preview(
    caller: &AuthenticatedCaller,
    owner: StackOwner,
) -> anyhow::Result<AssembledPromptStack> {
    let mut tx = read(caller).await?;
    let cfg = queries::configuration::load_configuration_in(&mut tx).await?;
    let (own, memory) = match &owner {
        StackOwner::Bot(id) => {
            let bot = queries::bots::by_id_in(&mut tx, caller.principal().user_id(), id)
                .await?
                .ok_or(Failure::Missing)?;
            (bot.instructions, Some(bot.memory))
        }
        StackOwner::Agent(_) => (owner_text(&mut tx, &cfg, caller, &owner).await?, None),
    };
    let mut preview = assemble(&cfg.preferences.prompts, &owner, &own)?;
    preview.memory = memory;
    scrub_preview(&mut tx, preview).await
}

/// Preview an unsaved bot without creating an identity, stack or memory file.
pub async fn preview_draft(
    caller: &AuthenticatedCaller,
    draft: DraftBotPrompt,
) -> anyhow::Result<AssembledPromptStack> {
    anyhow::ensure!(
        draft.instructions.len() <= MAX_PROMPT_BODY_BYTES
            && draft.reminder.len() <= MAX_PROMPT_BODY_BYTES
            && draft.remind_every <= 1000,
        Failure::Invalid
    );
    let mut tx = read(caller).await?;
    let mut cfg = queries::configuration::load_configuration_in(&mut tx).await?;
    let mut preview = if let Some(id) = draft.agent_id.filter(|id| !id.is_empty()) {
        let owner = StackOwner::Agent(id);
        let own = owner_text(&mut tx, &cfg, caller, &owner).await?;
        assemble(&cfg.preferences.prompts, &owner, &own)?
    } else {
        // The empty ID is not a valid persisted bot ID.
        let id = String::new();
        cfg.preferences.prompts.bots.insert(
            id.clone(),
            PromptStack {
                remind_every: draft.remind_every,
                blocks: vec![PromptBlock {
                    id: "draft-reminder".into(),
                    part: PromptKind::Reminder,
                    on: true,
                    content: BlockContent::Text {
                        name: "Reminder".into(),
                        body: draft.reminder,
                        from: None,
                    },
                }],
            },
        );
        assemble(
            &cfg.preferences.prompts,
            &StackOwner::Bot(id),
            &draft.instructions,
        )?
    };
    preview.memory = Some(draft.memory);
    scrub_preview(&mut tx, preview).await
}

async fn scrub_preview(
    tx: &mut Transaction<'_>,
    mut preview: AssembledPromptStack,
) -> anyhow::Result<AssembledPromptStack> {
    let scrub = crate::credentials::scrub::Scrubber::load_in(tx).await?;
    preview.system = scrub.redact_output(&preview.system);
    preview.reminder = scrub.redact_output(&preview.reminder);
    for name in &mut preview.reminder_prompt_names {
        *name = scrub.redact_output(name);
    }
    Ok(preview)
}

fn save_entry(state: &mut PromptSettings, request: SavePrompt, now: i64) {
    let existing = state
        .library
        .iter_mut()
        .find(|prompt| prompt.id == request.id);
    let prompt = LibraryPrompt {
        id: request.id,
        name: request.name.trim().to_owned(),
        body: request.body,
        kind: request.kind,
        everyone: request.everyone,
        created_at: existing.as_ref().map_or(now, |old| old.created_at),
    };
    for stack in state.agents.values_mut().chain(state.bots.values_mut()) {
        stack.blocks.retain(|block| {
            !matches!(&block.content,
            BlockContent::Inherited { prompt_id, assigned_part }
                if prompt_id == &prompt.id && !prompt.everyone.contains(assigned_part))
        });
    }
    if let Some(existing) = existing {
        *existing = prompt;
    } else {
        state.library.push(prompt);
    }
}

fn remove_entry(state: &mut PromptSettings, id: &str) -> Result<(), Failure> {
    let at = state
        .library
        .iter()
        .position(|prompt| prompt.id == id)
        .ok_or(Failure::Missing)?;
    let prompt = state.library.remove(at);
    for stack in state.agents.values_mut().chain(state.bots.values_mut()) {
        stack.blocks.retain_mut(|block| match &mut block.content {
            BlockContent::Copy {
                prompt_id,
                body,
                from,
            } if prompt_id.as_str() == id => {
                block.content = BlockContent::Text {
                    name: prompt.name.clone(),
                    body: std::mem::take(body),
                    from: from.take(),
                };
                true
            }
            BlockContent::Linked { prompt_id } | BlockContent::Inherited { prompt_id, .. } => {
                prompt_id.as_str() != id
            }
            _ => true,
        });
    }
    Ok(())
}

fn reorder(stack: &mut PromptStack, request: &ReorderStack) -> Result<(), Failure> {
    let index = stack
        .blocks
        .iter()
        .position(|b| b.id == request.block_id)
        .ok_or(Failure::Missing)?;
    let mut block = stack.blocks.remove(index);
    block.part = request.part;
    let start = stack.blocks.partition_point(|b| b.part < request.part);
    let end = stack.blocks.partition_point(|b| b.part <= request.part);
    stack
        .blocks
        .insert(start + request.index.min(end - start), block);
    Ok(())
}

async fn read<'a>(caller: &'a AuthenticatedCaller) -> anyhow::Result<Transaction<'a>> {
    anyhow::ensure!(caller.principal().is_admin(), Failure::Forbidden);
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    Ok(tx)
}

async fn write(caller: &AuthenticatedCaller) -> anyhow::Result<Transaction<'_>> {
    anyhow::ensure!(caller.principal().is_admin(), Failure::Forbidden);
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    Ok(tx)
}

async fn observed(tx: &mut Transaction<'_>, revision: i64) -> anyhow::Result<Configuration> {
    let cfg = queries::configuration::load_configuration_in(tx).await?;
    anyhow::ensure!(cfg.revision == revision, Failure::Conflict);
    Ok(cfg)
}

async fn owner_text(
    tx: &mut Transaction<'_>,
    cfg: &Configuration,
    caller: &AuthenticatedCaller,
    owner: &StackOwner,
) -> anyhow::Result<String> {
    match owner {
        StackOwner::Agent(id) => cfg
            .agents
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.prompt.clone())
            .ok_or_else(|| Failure::Missing.into()),
        StackOwner::Bot(id) => queries::bots::by_id_in(tx, caller.principal().user_id(), id)
            .await?
            .map(|bot| bot.instructions)
            .ok_or_else(|| Failure::Missing.into()),
    }
}

fn uses(state: &PromptSettings, owner: StackOwner, name: String, result: &mut Vec<PromptUse>) {
    for block in effective_stack(state, &owner).blocks {
        let (prompt_id, mode) = match block.content {
            BlockContent::Linked { prompt_id } => (prompt_id, PromptUseMode::Linked),
            BlockContent::Copy { prompt_id, .. } => (prompt_id, PromptUseMode::Copy),
            BlockContent::Inherited { prompt_id, .. } => (prompt_id, PromptUseMode::Inherited),
            _ => continue,
        };
        result.push(PromptUse {
            owner: owner.clone(),
            owner_name: name.clone(),
            prompt_id,
            part: block.part,
            on: block.on,
            mode,
        });
    }
}

async fn library_view(
    tx: &mut Transaction<'_>,
    caller: &AuthenticatedCaller,
    cfg: Configuration,
    id: Option<&str>,
) -> anyhow::Result<LibraryView> {
    let state = cfg.preferences.prompts;
    if let Some(id) = id {
        anyhow::ensure!(state.library_prompt(id).is_some(), Failure::Missing);
    }
    let mut usage = Vec::new();
    for agent in cfg.agents {
        uses(&state, StackOwner::Agent(agent.id), agent.name, &mut usage);
    }
    for (id, name) in queries::bots::names_in(tx, caller.principal().user_id()).await? {
        uses(&state, StackOwner::Bot(id), name, &mut usage);
    }
    usage.retain(|entry| id.is_none_or(|id| entry.prompt_id == id));
    let prompts = state
        .library
        .into_iter()
        .filter(|p| id.is_none_or(|id| p.id == id))
        .collect();
    Ok(LibraryView {
        revision: cfg.revision,
        prompts,
        uses: usage,
    })
}

pub async fn library(
    caller: &AuthenticatedCaller,
    id: Option<String>,
) -> anyhow::Result<LibraryView> {
    let mut tx = read(caller).await?;
    let cfg = queries::configuration::load_configuration_in(&mut tx).await?;
    library_view(&mut tx, caller, cfg, id.as_deref()).await
}

pub async fn save_prompt(
    caller: &AuthenticatedCaller,
    request: SavePrompt,
) -> anyhow::Result<LibraryView> {
    let mut tx = write(caller).await?;
    let mut cfg = observed(&mut tx, request.expected_revision).await?;
    let id = request.id.clone();
    save_entry(
        &mut cfg.preferences.prompts,
        request,
        i64::try_from(crate::storage::unix_timestamp()?)?,
    );
    service::stage_prompt_edit(&mut tx, caller, &mut cfg).await?;
    let result = library_view(&mut tx, caller, cfg, Some(&id)).await?;
    tx.commit().await?;
    Ok(result)
}

pub async fn prompt_file_exists(
    caller: &crate::identity::caller::AuthenticatedCaller,
    project_id: String,
    path: String,
) -> anyhow::Result<bool> {
    if !crate::runs::admission::valid_selection_id(&project_id)
        || !kanto_contracts::configuration::TailFile::valid_path(&path)
    {
        return Err(Failure::Invalid.into());
    }
    #[cfg(unix)]
    {
        use crate::projects::Directory;
        use crate::storage::db::queries::projects;
        let resources = caller.resources();
        let mut tx = resources.store.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let (project, device, inode) = projects::visible_workspace_in(
            &mut tx,
            caller.principal().user_id(),
            Some(&project_id),
            None,
        )
        .await?
        .ok_or(Failure::Forbidden)?;
        tx.commit().await?;
        let expected = (project.path, device, inode);
        let (path_root, device, inode) = expected.clone();
        let exists = tokio::task::spawn_blocking(move || {
            Directory::open(&path_root, &device, &inode)?.regular_file_exists(&path)
        })
        .await??;
        let mut tx = resources.store.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let current = projects::visible_workspace_in(
            &mut tx,
            caller.principal().user_id(),
            Some(&project_id),
            None,
        )
        .await?
        .map(|(project, device, inode)| (project.path, device, inode));
        if current.as_ref() != Some(&expected) {
            return Err(Failure::Forbidden.into());
        }
        tx.commit().await?;
        Ok(exists)
    }
    #[cfg(not(unix))]
    {
        let _ = caller;
        anyhow::bail!("Prompt file checks are unavailable on this machine.")
    }
}

pub async fn delete_prompt(
    caller: &AuthenticatedCaller,
    request: DeletePrompt,
) -> anyhow::Result<LibraryView> {
    let mut tx = write(caller).await?;
    let mut cfg = observed(&mut tx, request.expected_revision).await?;
    remove_entry(&mut cfg.preferences.prompts, &request.id)?;
    service::stage_prompt_edit(&mut tx, caller, &mut cfg).await?;
    let result = library_view(&mut tx, caller, cfg, None).await?;
    tx.commit().await?;
    Ok(result)
}

async fn memory_file_block(
    tx: &mut Transaction<'_>,
    caller: &AuthenticatedCaller,
    owner: &StackOwner,
) -> anyhow::Result<Option<MemoryFileBlock>> {
    let enabled = match owner {
        StackOwner::Bot(id) => {
            queries::bots::by_id_in(tx, caller.principal().user_id(), id)
                .await?
                .ok_or(Failure::Missing)?
                .memory
                .file
        }
        StackOwner::Agent(_) => {
            queries::settings_context_memory::captured_settings(tx)
                .await?
                .settings
                .layers
                .file
        }
    };
    Ok(enabled.then(|| MemoryFileBlock {
        name: "memory.md".into(),
    }))
}

pub async fn stack(caller: &AuthenticatedCaller, owner: StackOwner) -> anyhow::Result<StackView> {
    let mut tx = read(caller).await?;
    let cfg = queries::configuration::load_configuration_in(&mut tx).await?;
    let owner_text = owner_text(&mut tx, &cfg, caller, &owner).await?;
    let stack = effective_stack(&cfg.preferences.prompts, &owner);
    let memory_file = memory_file_block(&mut tx, caller, &owner).await?;
    Ok(StackView {
        revision: cfg.revision,
        owner,
        owner_text,
        stack,
        memory_file,
    })
}

async fn edit_stack(
    caller: &AuthenticatedCaller,
    expected_revision: i64,
    owner: StackOwner,
    edit: impl FnOnce(PromptStack) -> Result<PromptStack, Failure>,
) -> anyhow::Result<StackView> {
    let mut tx = write(caller).await?;
    let mut cfg = observed(&mut tx, expected_revision).await?;
    let owner_text = owner_text(&mut tx, &cfg, caller, &owner).await?;
    let state = &mut cfg.preferences.prompts;
    let mut stack = edit(effective_stack(state, &owner))?;
    stack.blocks.sort_by_key(|block| block.part);
    let (stacks, id) = match &owner {
        StackOwner::Agent(id) => (&mut state.agents, id),
        StackOwner::Bot(id) => (&mut state.bots, id),
    };
    stacks.insert(id.clone(), stack);
    service::stage_prompt_edit(&mut tx, caller, &mut cfg).await?;
    let stack = effective_stack(&cfg.preferences.prompts, &owner);
    let memory_file = memory_file_block(&mut tx, caller, &owner).await?;
    tx.commit().await?;
    Ok(StackView {
        revision: cfg.revision,
        owner,
        owner_text,
        stack,
        memory_file,
    })
}

pub async fn save_stack(
    caller: &AuthenticatedCaller,
    request: SaveStack,
) -> anyhow::Result<StackView> {
    edit_stack(caller, request.expected_revision, request.owner, |_| {
        Ok(request.stack)
    })
    .await
}

pub async fn reorder_stack(
    caller: &AuthenticatedCaller,
    request: ReorderStack,
) -> anyhow::Result<StackView> {
    edit_stack(
        caller,
        request.expected_revision,
        request.owner.clone(),
        |mut stack| {
            reorder(&mut stack, &request)?;
            Ok(stack)
        },
    )
    .await
}

#[cfg(test)]
mod tests;
