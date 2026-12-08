//! Slash-command catalog for composer completion.

/// A slash command the graphical composer dispatches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommand {
    /// Command as typed, including the leading `/`.
    pub name: &'static str,
    /// Argument hint shown after the command name.
    pub args: &'static str,
    /// One-line description shown in the completion menu.
    pub description: &'static str,
}

/// Commands the graphical composer routes. Frontends own dispatch; this
/// catalog only supplies identities for completion.
pub const COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/plan",
        args: "<request>",
        description: "Propose a plan without editing",
    },
    SlashCommand {
        name: "/goal",
        args: "[objective | --clear]",
        description: "Show or set this chat's goal; setting one opens a plan.",
    },
];

/// Commands matching the command token currently being typed. Empty once the
/// command token is finished (whitespace present) or the draft is not a slash
/// command.
pub fn completions(input: &str) -> Vec<SlashCommand> {
    let trimmed = input.trim_start();
    let token = trimmed.split_whitespace().next().unwrap_or("");
    if !token.starts_with('/') || trimmed.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let needle = token.to_ascii_lowercase();
    COMMANDS
        .iter()
        .copied()
        .filter(|command| command.name.starts_with(&needle))
        .collect()
}

/// The command a draft already matches exactly, if any. A fully typed command
/// submits; it is not completed.
pub fn typed(input: &str) -> Option<SlashCommand> {
    let trimmed = input.trim();
    COMMANDS
        .iter()
        .copied()
        .find(|command| command.name.eq_ignore_ascii_case(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_filter_while_the_command_token_is_typed() {
        assert_eq!(completions("/"), COMMANDS.to_vec());
        assert_eq!(completions("/p"), vec![COMMANDS[0]]);
        assert_eq!(completions(" /GO"), vec![COMMANDS[1]]);
        assert!(completions("").is_empty());
        assert!(completions("/plans").is_empty());
        assert!(completions("/plan Fix the failing tests").is_empty());
        assert!(completions("what about /plan").is_empty());
        assert!(completions("/goal --clear").is_empty());
    }

    #[test]
    fn exact_command_typing_is_submission_not_completion() {
        assert_eq!(typed("/goal"), Some(COMMANDS[1]));
        assert_eq!(typed(" /Goal "), Some(COMMANDS[1]));
        assert_eq!(typed("/plan"), Some(COMMANDS[0]));
        assert_eq!(typed("/"), None);
        assert_eq!(typed("/goal now"), None);
        assert_eq!(typed("ordinary request"), None);
    }
}
