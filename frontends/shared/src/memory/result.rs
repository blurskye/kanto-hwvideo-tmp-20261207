//! Memory tool results for people, shared by both clients.

/// Memory tool output as markdown for people. Ids (`mem_…`) and versions are for the
/// model's follow-up calls, so a listed entry becomes its title, text and a muted
/// details line, and an id inside a sentence is dropped.
pub fn markdown(output: &str) -> String {
    /// The text after `mem_<id> v<n> · ` on a line that starts a listed entry.
    fn after_id(line: &str) -> Option<&str> {
        line.strip_prefix("mem_")?
            .split_once(" · ")
            .map(|(_, rest)| rest)
    }
    fn entry_markdown(details: &str, lines: &[&str]) -> String {
        let mut lines = lines.iter().copied();
        let title = lines.next().unwrap_or_default();
        let text = lines.collect::<Vec<_>>().join("\n");
        format!("**{title}**\n\n{text}\n\n_{details}_")
    }
    let mut blocks: Vec<String> = Vec::new();
    // The entry being read: its details line, then title, optional "When:" and text lines.
    let mut entry: Option<(&str, Vec<&str>)> = None;
    for line in output.lines() {
        if let Some(details) = after_id(line) {
            if let Some((details, lines)) = entry.take() {
                blocks.push(entry_markdown(details, &lines));
            }
            entry = Some((details, Vec::new()));
        } else if let Some((_, lines)) = entry.as_mut() {
            lines.push(line.strip_prefix("  ").unwrap_or(line));
        } else if let Some(item) = line.strip_prefix("- ") {
            // A folder listing: `- mem_<id> v<n> · <kind>: <title>`.
            blocks.push(format!(
                "- {}",
                without_memory_ids(after_id(item).unwrap_or(item))
            ));
        } else {
            blocks.push(without_memory_ids(line));
        }
    }
    if let Some((details, lines)) = entry {
        blocks.push(entry_markdown(details, &lines));
    }
    blocks.join("\n\n")
}

/// Drops `mem_…` ids from a sentence, with the version that only means something next to one.
fn without_memory_ids(line: &str) -> String {
    let is_id = |word: &str| {
        let word = word.trim_matches(|c: char| "[](){}.,:;".contains(c));
        word.strip_prefix("mem_").is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let version = |word: &str| {
        let word = word.trim_end_matches(|c: char| ".,:;".contains(c));
        word.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let words: Vec<&str> = line.split(' ').collect();
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        index += 1;
        if !is_id(word) {
            out.push(word.to_owned());
            continue;
        }
        let mut last = word;
        if words.get(index).is_some_and(|w| version(w)) {
            last = words[index];
            index += 1;
        } else if words.get(index).is_some_and(|w| matches!(*w, "to" | "at"))
            && words.get(index + 1).is_some_and(|w| version(w))
        {
            last = words[index + 1];
            index += 2;
        }
        // Keep the sentence punctuation that followed the dropped words.
        let punctuation: String = last
            .chars()
            .rev()
            .take_while(|c| ".,:;".contains(*c))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if let Some(previous) = out.last_mut() {
            previous.push_str(&punctuation);
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_output_shows_text_without_ids() {
        assert_eq!(
            markdown("mem_ab12 v2 · Preference · All my chats · top level · not pinned\n  Favourite colour\n  The user's favourite colour is **teal**.\n  mem_body v3 · this is prose\n    indented"),
            "**Favourite colour**\n\nThe user's favourite colour is **teal**.\nmem_body v3 · this is prose\n  indented\n\n_Preference · All my chats · top level · not pinned_"
        );
        assert_eq!(
            markdown("Saved mem_ab12 v1: Favourite colour"),
            "Saved: Favourite colour"
        );
        assert_eq!(markdown("Forgot mem_ab12 at v3."), "Forgot.");
        assert_eq!(
            markdown("The user's favourite colour is **teal**. [mem_22e6]"),
            "The user's favourite colour is **teal**."
        );
        assert_eq!(
            markdown("- mem_ab12 v1 · preference: Favourite colour"),
            "- preference: Favourite colour"
        );
        assert_eq!(
            markdown("No matching saved memories."),
            "No matching saved memories."
        );
    }
}
