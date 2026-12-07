//! Shared prompt library and owner-local prompt stacks.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_PROMPT_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    System,
    Reminder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPrompt {
    pub id: String,
    pub name: String,
    pub kind: PromptKind,
    pub body: String,
    /// Unix seconds at creation.
    pub created_at: i64,
    /// The parts this prompt is sent in by default to every agent and bot.
    #[serde(default)]
    pub everyone: Vec<PromptKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum StackOwner {
    Agent(String),
    Bot(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptBlock {
    pub id: String,
    pub part: PromptKind,
    pub on: bool,
    #[serde(flatten)]
    pub content: BlockContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockContent {
    /// The text on the owner's profile.
    Own,
    Text {
        name: String,
        body: String,
        #[serde(default)]
        from: Option<String>,
    },
    Linked {
        prompt_id: String,
    },
    Copy {
        prompt_id: String,
        body: String,
        #[serde(default)]
        from: Option<String>,
    },
    Inherited {
        prompt_id: String,
        /// The original part of the library assignment; the block itself can move.
        assigned_part: PromptKind,
    },
}

impl PromptBlock {
    pub fn inherited_id(prompt_id: &str, part: PromptKind) -> String {
        let part = match part {
            PromptKind::System => "system",
            PromptKind::Reminder => "reminder",
        };
        format!("inherit:{part}:{prompt_id}")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptStack {
    pub blocks: Vec<PromptBlock>,
    /// Zero disables the reminder part.
    #[serde(default)]
    pub remind_every: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptSettings {
    pub library: Vec<LibraryPrompt>,
    pub agents: BTreeMap<String, PromptStack>,
    pub bots: BTreeMap<String, PromptStack>,
}

impl PromptSettings {
    pub fn stack(&self, owner: &StackOwner) -> Option<&PromptStack> {
        match owner {
            StackOwner::Agent(id) => self.agents.get(id),
            StackOwner::Bot(id) => self.bots.get(id),
        }
    }

    pub fn library_prompt(&self, id: &str) -> Option<&LibraryPrompt> {
        self.library.iter().find(|prompt| prompt.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryView {
    pub revision: i64,
    pub prompts: Vec<LibraryPrompt>,
    pub uses: Vec<PromptUse>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptUse {
    pub owner: StackOwner,
    pub owner_name: String,
    pub prompt_id: String,
    pub part: PromptKind,
    pub on: bool,
    pub mode: PromptUseMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptUseMode {
    Linked,
    Copy,
    Inherited,
}

/// Unsaved bot inputs for the same stack preview used by saved bots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftBotPrompt {
    pub agent_id: Option<String>,
    pub instructions: String,
    pub reminder: String,
    pub remind_every: u16,
    pub memory: crate::memory::MemoryLayers,
}

/// The active blocks in their model-facing order, before runtime-only context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssembledPromptStack {
    pub system: String,
    pub reminder: String,
    /// Ordered labels of the nonempty reminder blocks that were assembled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminder_prompt_names: Vec<String>,
    #[serde(default)]
    pub remind_every: u16,
    /// Enabled memory layers, without injecting live memory into the preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::memory::MemoryLayers>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackView {
    pub revision: i64,
    pub owner: StackOwner,
    pub owner_text: String,
    pub stack: PromptStack,
    /// Derived, read-only memory-file block after the system prompts.
    pub memory_file: Option<MemoryFileBlock>,
}

/// A memory folder contributes a runtime block, never editable prompt text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFileBlock {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavePrompt {
    pub expected_revision: i64,
    /// The caller's stable id for the new prompt, or the existing prompt's id.
    pub id: String,
    pub name: String,
    pub kind: PromptKind,
    pub body: String,
    pub everyone: Vec<PromptKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletePrompt {
    pub expected_revision: i64,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveStack {
    pub expected_revision: i64,
    pub owner: StackOwner,
    pub stack: PromptStack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReorderStack {
    pub expected_revision: i64,
    pub owner: StackOwner,
    /// Move one block to an index within the selected part.
    pub block_id: String,
    pub part: PromptKind,
    pub index: usize,
}

const PERSONAL_TEXT_ID: &str = "personal-instructions";

impl PromptSettings {
    pub fn personal_text(&self, agent_id: &str) -> &str {
        self.agents
            .get(agent_id)
            .and_then(|stack| {
                stack.blocks.iter().find_map(|block| match &block.content {
                    BlockContent::Text { body, .. } if block.id == PERSONAL_TEXT_ID => {
                        Some(body.as_str())
                    }
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    pub fn set_personal_text(&mut self, agent_id: &str, text: String) {
        if text.is_empty() {
            if let Some(stack) = self.agents.get_mut(agent_id) {
                stack.blocks.retain(|block| block.id != PERSONAL_TEXT_ID);
                if stack.blocks.is_empty() && stack.remind_every == 0 {
                    self.agents.remove(agent_id);
                }
            }
            return;
        }
        let stack = self.agents.entry(agent_id.to_owned()).or_default();
        if let Some(PromptBlock {
            content: BlockContent::Text { body, .. },
            ..
        }) = stack
            .blocks
            .iter_mut()
            .find(|block| block.id == PERSONAL_TEXT_ID)
        {
            *body = text;
        } else {
            stack.blocks.retain(|block| block.id != PERSONAL_TEXT_ID);
            stack.blocks.push(PromptBlock {
                id: PERSONAL_TEXT_ID.into(),
                part: PromptKind::System,
                on: true,
                content: BlockContent::Text {
                    name: "Personal instructions".into(),
                    body: text,
                    from: None,
                },
            });
        }
    }
}
