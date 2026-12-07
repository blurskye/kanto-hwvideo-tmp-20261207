//! Shared slash-command syntax. Parsing a goal never starts an agent run.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalCommand {
    Show,
    Set(String),
    Clear,
}

impl GoalCommand {
    /// Setting a goal needs inference; viewing or clearing it does not.
    pub fn has_required_model(&self, has_model: bool) -> bool {
        has_model || !matches!(self, Self::Set(_))
    }
}

pub fn parse(input: &str) -> Option<GoalCommand> {
    let tail = input.trim().strip_prefix("/goal")?;
    if tail.is_empty() {
        return Some(GoalCommand::Show);
    }
    if !tail.starts_with(char::is_whitespace) {
        return None;
    }
    Some(match tail.trim() {
        "" => GoalCommand::Show,
        "--clear" => GoalCommand::Clear,
        value => GoalCommand::Set(value.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_commands_are_explicit_and_preserve_the_objective() {
        assert_eq!(parse(" /goal "), Some(GoalCommand::Show));
        assert_eq!(parse("/goal --clear"), Some(GoalCommand::Clear));
        assert_eq!(
            parse("/goal Ship café\nwith tests"),
            Some(GoalCommand::Set("Ship café\nwith tests".into()))
        );
        assert_eq!(parse("/goal clear"), Some(GoalCommand::Set("clear".into())));
        assert_eq!(parse("/goals"), None);
        assert_eq!(parse("ordinary request"), None);
    }
}
