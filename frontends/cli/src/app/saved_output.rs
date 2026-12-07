//! Format stored memories for terminal inspection.

pub(crate) fn format_memories(items: &[kanto_contracts::memory::StoredMemory]) -> String {
    if items.is_empty() {
        return "No saved memories match.".into();
    }
    items
        .iter()
        .map(|m| {
            let mut row = format!("{} · {}", m.title, kanto_frontend_shared::memory::meta(m));
            if let Some(when) = m.when.as_deref().filter(|when| !when.is_empty()) {
                row.push_str(&format!("\n  When: {when}"));
            }
            row.push_str(&format!("\n  {}", m.content.replace('\n', " ")));
            row
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
