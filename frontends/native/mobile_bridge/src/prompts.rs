//! The prompt library and each agent's and bot's prompt stack on the selected machine. The
//! library and every stack share the machine's settings revision: a save names the revision it
//! read, and the machine refuses it when anything changed since.

use crate::api::{
    LibraryPromptRow, PhoneBlockContent, PhoneLibrarySave, PhonePromptBlock, PhonePromptLibrary,
    PhonePromptPart, PhonePromptPreview, PhonePromptStack, PhonePromptUse, PhonePromptUseMode,
    PhoneStackOwner, PhoneStackSave,
};
use crate::machines::{self, describe};
use kanto_client::{
    connection::ClientError,
    prompts::{PromptConnection, PromptStackPreviewConnection},
};
use kanto_contracts::prompts::{
    BlockContent, DeletePrompt, LibraryView, PromptBlock, PromptKind, PromptStack, PromptUse,
    PromptUseMode, SavePrompt, SaveStack, StackOwner, StackView,
};

pub(crate) async fn library(machine_id: String) -> Result<PhonePromptLibrary, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection.list_prompts().await.map_err(describe)?;
    Ok(view.into())
}

/// Adds the prompt, or changes the one with its id, then reads the whole library back.
pub(crate) async fn save_prompt(
    machine_id: String,
    revision: i64,
    prompt: LibraryPromptRow,
) -> Result<PhoneLibrarySave, String> {
    let connection = machines::connection(&machine_id)?;
    let request = SavePrompt {
        expected_revision: revision,
        id: prompt.id,
        name: prompt.name,
        kind: prompt.part.into(),
        body: prompt.body,
        everyone: prompt.everyone.into_iter().map(Into::into).collect(),
    };
    let saved = connection.save_prompt(request).await;
    library_after(&connection, saved).await
}

/// Deletes the prompt: linked uses go with it, copies stay as written text.
pub(crate) async fn delete_prompt(
    machine_id: String,
    revision: i64,
    id: String,
) -> Result<PhoneLibrarySave, String> {
    let connection = machines::connection(&machine_id)?;
    let request = DeletePrompt {
        expected_revision: revision,
        id,
    };
    let deleted = connection.delete_prompt(request).await;
    library_after(&connection, deleted).await
}

async fn library_after(
    connection: &impl PromptConnection,
    result: Result<LibraryView, ClientError>,
) -> Result<PhoneLibrarySave, String> {
    match result {
        Ok(_) => {
            let view = connection.list_prompts().await.map_err(describe)?;
            Ok(PhoneLibrarySave::Saved {
                library: view.into(),
            })
        }
        Err(ClientError::Conflict) => Ok(PhoneLibrarySave::Changed),
        Err(error) => Err(describe(error)),
    }
}

pub(crate) async fn stack(
    machine_id: String,
    owner: PhoneStackOwner,
) -> Result<PhonePromptStack, String> {
    let connection = machines::connection(&machine_id)?;
    let view = connection
        .read_prompt_stack(owner.into())
        .await
        .map_err(describe)?;
    Ok(view.into())
}

/// Replaces the owner's stack. The machine adds back what every agent and bot gets and the
/// owner's own instructions when a stack leaves them out.
pub(crate) async fn save_stack(
    machine_id: String,
    revision: i64,
    owner: PhoneStackOwner,
    blocks: Vec<PhonePromptBlock>,
    remind_every: u16,
) -> Result<PhoneStackSave, String> {
    let connection = machines::connection(&machine_id)?;
    let request = SaveStack {
        expected_revision: revision,
        owner: owner.into(),
        stack: PromptStack {
            blocks: blocks.into_iter().map(Into::into).collect(),
            remind_every,
        },
    };
    match connection.save_prompt_stack(request).await {
        Ok(view) => Ok(PhoneStackSave::Saved { stack: view.into() }),
        Err(ClientError::Conflict) => Ok(PhoneStackSave::Changed),
        Err(error) => Err(describe(error)),
    }
}

/// The owner's system prompt and reminder prompt as the machine puts them together.
pub(crate) async fn preview(
    machine_id: String,
    owner: PhoneStackOwner,
) -> Result<PhonePromptPreview, String> {
    let connection = machines::connection(&machine_id)?;
    let preview = connection
        .preview_prompt_stack(owner.into())
        .await
        .map_err(describe)?;
    Ok(PhonePromptPreview {
        system: preview.system,
        reminder: preview.reminder,
        remind_every: preview.remind_every,
    })
}

impl From<LibraryView> for PhonePromptLibrary {
    fn from(view: LibraryView) -> Self {
        Self {
            revision: view.revision,
            prompts: view
                .prompts
                .into_iter()
                .map(LibraryPromptRow::from)
                .collect(),
            uses: view.uses.into_iter().map(PhonePromptUse::from).collect(),
        }
    }
}

impl From<PromptUse> for PhonePromptUse {
    fn from(entry: PromptUse) -> Self {
        Self {
            owner: entry.owner.into(),
            owner_name: entry.owner_name,
            prompt_id: entry.prompt_id,
            part: entry.part.into(),
            on: entry.on,
            mode: match entry.mode {
                PromptUseMode::Linked => PhonePromptUseMode::Linked,
                PromptUseMode::Copy => PhonePromptUseMode::Copy,
                PromptUseMode::Inherited => PhonePromptUseMode::Inherited,
            },
        }
    }
}

impl From<StackView> for PhonePromptStack {
    fn from(view: StackView) -> Self {
        Self {
            revision: view.revision,
            owner_text: view.owner_text,
            blocks: view.stack.blocks.into_iter().map(Into::into).collect(),
            remind_every: view.stack.remind_every,
        }
    }
}

impl From<PromptBlock> for PhonePromptBlock {
    fn from(block: PromptBlock) -> Self {
        Self {
            id: block.id,
            part: block.part.into(),
            on: block.on,
            content: match block.content {
                BlockContent::Own => PhoneBlockContent::Own,
                BlockContent::Text { name, body, from } => {
                    PhoneBlockContent::Text { name, body, from }
                }
                BlockContent::Linked { prompt_id } => PhoneBlockContent::Linked { prompt_id },
                BlockContent::Copy {
                    prompt_id,
                    body,
                    from,
                } => PhoneBlockContent::Copy {
                    prompt_id,
                    body,
                    from,
                },
                BlockContent::Inherited {
                    prompt_id,
                    assigned_part,
                } => PhoneBlockContent::Inherited {
                    prompt_id,
                    assigned_part: assigned_part.into(),
                },
            },
        }
    }
}

impl From<PhonePromptBlock> for PromptBlock {
    fn from(block: PhonePromptBlock) -> Self {
        Self {
            id: block.id,
            part: block.part.into(),
            on: block.on,
            content: match block.content {
                PhoneBlockContent::Own => BlockContent::Own,
                PhoneBlockContent::Text { name, body, from } => {
                    BlockContent::Text { name, body, from }
                }
                PhoneBlockContent::Linked { prompt_id } => BlockContent::Linked { prompt_id },
                PhoneBlockContent::Copy {
                    prompt_id,
                    body,
                    from,
                } => BlockContent::Copy {
                    prompt_id,
                    body,
                    from,
                },
                PhoneBlockContent::Inherited {
                    prompt_id,
                    assigned_part,
                } => BlockContent::Inherited {
                    prompt_id,
                    assigned_part: assigned_part.into(),
                },
            },
        }
    }
}

impl From<PhonePromptPart> for PromptKind {
    fn from(part: PhonePromptPart) -> Self {
        match part {
            PhonePromptPart::System => Self::System,
            PhonePromptPart::Reminder => Self::Reminder,
        }
    }
}

impl From<PhoneStackOwner> for StackOwner {
    fn from(owner: PhoneStackOwner) -> Self {
        match owner {
            PhoneStackOwner::Agent { id } => Self::Agent(id),
            PhoneStackOwner::Bot { id } => Self::Bot(id),
        }
    }
}

impl From<StackOwner> for PhoneStackOwner {
    fn from(owner: StackOwner) -> Self {
        match owner {
            StackOwner::Agent(id) => Self::Agent { id },
            StackOwner::Bot(id) => Self::Bot { id },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_keeps_every_block_through_the_phone() {
        let view: StackView = serde_json::from_value(serde_json::json!({
            "revision": 4,
            "owner": {"kind": "bot", "id": "scout"},
            "owner_text": "Find prices.",
            "stack": {"remind_every": 3, "blocks": [
                {"id": "inherit:system:kanto-system", "part": "system", "on": false,
                 "kind": "inherited", "prompt_id": "kanto-system", "assigned_part": "system"},
                {"id": "own", "part": "system", "on": true, "kind": "own"},
                {"id": "b1", "part": "system", "on": true, "kind": "linked",
                 "prompt_id": "cite"},
                {"id": "b2", "part": "reminder", "on": true, "kind": "copy",
                 "prompt_id": "budget", "body": "Stay in budget.", "from": "Sol"},
                {"id": "b3", "part": "reminder", "on": false, "kind": "text",
                 "name": "Check", "body": "Check the plan.", "from": null}
            ]}
        }))
        .unwrap();
        let stack = view.stack.clone();
        let phone = PhonePromptStack::from(view);
        assert_eq!((phone.revision, phone.remind_every), (4, 3));
        assert_eq!(phone.owner_text, "Find prices.");
        assert_eq!(
            phone.blocks[3].content,
            PhoneBlockContent::Copy {
                prompt_id: "budget".into(),
                body: "Stay in budget.".into(),
                from: Some("Sol".into()),
            }
        );
        let back: Vec<PromptBlock> = phone.blocks.into_iter().map(Into::into).collect();
        assert_eq!(back, stack.blocks);
    }

    #[test]
    fn the_library_says_who_uses_each_prompt_and_how() {
        let view: LibraryView = serde_json::from_value(serde_json::json!({
            "revision": 9,
            "prompts": [{"id": "cite", "name": "Cite sources", "kind": "reminder",
                         "body": "Link every claim.", "created_at": 1,
                         "everyone": ["system"]}],
            "uses": [{"owner": {"kind": "agent", "id": "atlas"}, "owner_name": "Atlas",
                      "prompt_id": "cite", "part": "system", "on": false,
                      "mode": "inherited"}]
        }))
        .unwrap();
        let library = PhonePromptLibrary::from(view);
        assert_eq!(library.revision, 9);
        assert_eq!(library.prompts[0].part, PhonePromptPart::Reminder);
        assert_eq!(library.prompts[0].everyone, [PhonePromptPart::System]);
        assert_eq!(
            library.uses,
            [PhonePromptUse {
                owner: PhoneStackOwner::Agent { id: "atlas".into() },
                owner_name: "Atlas".into(),
                prompt_id: "cite".into(),
                part: PhonePromptPart::System,
                on: false,
                mode: PhonePromptUseMode::Inherited,
            }]
        );
    }
}
