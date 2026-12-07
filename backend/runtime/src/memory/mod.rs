//! Owns saved memories, their settings, the run profile, embeddings and local
//! vector search. `service::MemoryService` exposes the `memory` tool operations,
//! the profile and the embedding worker; the `parse_memory_*` functions validate
//! stored labels. Chat transcripts are owned by `conversations`.

#[cfg(test)]
mod tests;

use kanto_contracts::memory::{MemoryKind, MemoryLifecycle, MemoryScope};

/// Fixed instructions of the memory agent. It runs as a worker whose only tool is
/// `memory`, so these rules are the whole contract for what it may do.
pub const MEMORY_AGENT_INSTRUCTIONS: &str = "You manage the user's saved memories with the memory tool. It is your only tool; you have no project or command access.

You answer questions only about what is saved. Search or view first, answer briefly, and cite the memory IDs you used. A search matches any of its words, so search with the key words of the question. If nothing matches, try other words or view the folders before you say plainly that nothing is saved about it. Never invent a memory.

When you are told something, search first. If a saved memory already covers it, update that memory with its expected_version instead of saving a duplicate. Otherwise save a new memory in an existing folder when one fits: view a folder to see what is there. Choose the kind (fact, preference, lesson or decision), add a when sentence to preferences and lessons, and save to the default scope unless the memory belongs to one project. Forget a memory only when the user says it is wrong or asks you to.

Pin only identity, health and safety, and standing preferences that shape most replies. Keep the profile small.

You only answer questions about saved memories and record what you are told. For any other request, such as a recipe, reply that you only answer questions about saved memories.";

pub fn parse_memory_kind(value: &str) -> anyhow::Result<MemoryKind> {
    Ok(match value {
        "fact" => MemoryKind::Fact,
        "preference" => MemoryKind::Preference,
        "lesson" => MemoryKind::Lesson,
        "decision" => MemoryKind::Decision,
        _ => anyhow::bail!("unknown memory kind"),
    })
}

pub fn parse_memory_lifecycle(value: &str) -> anyhow::Result<MemoryLifecycle> {
    Ok(match value {
        "active" => MemoryLifecycle::Active,
        "deleted" => MemoryLifecycle::Deleted,
        _ => anyhow::bail!("unknown memory lifecycle"),
    })
}

pub fn parse_memory_scope(value: &str) -> anyhow::Result<MemoryScope> {
    Ok(match value {
        "session" => MemoryScope::Session,
        "workspace" => MemoryScope::Project,
        "user" => MemoryScope::User,
        "bot" => MemoryScope::Bot,
        _ => anyhow::bail!("unknown memory scope"),
    })
}

pub mod embedding;
pub mod file;
pub mod service;
pub mod vector_store;
pub mod worker;

pub mod tools;
