//! Shared one-shot `/plan <request>` syntax.

/// Returns the plan request after removing just the command and its separator.
pub fn parse(input: &str) -> Option<&str> {
    let tail = input.trim_start().strip_prefix("/plan")?;
    if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
        return None;
    }
    // Only the command separator is syntax; preserve the body verbatim.
    let body = if let Some(body) = tail.strip_prefix("\r\n") {
        body
    } else {
        tail.chars()
            .next()
            .map_or(tail, |separator| &tail[separator.len_utf8()..])
    };
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_commands_are_explicit_and_preserve_the_request() {
        assert_eq!(parse(" /plan "), Some(""));
        assert_eq!(
            parse("/plan Design café\nwith tests"),
            Some("Design café\nwith tests")
        );
        assert_eq!(parse("/plans something"), None);
        assert_eq!(parse("ordinary request"), None);
        assert_eq!(parse(" /plan  Ω\r\n你好\n\n"), Some(" Ω\r\n你好\n\n"));
        assert_eq!(parse("/plan\r\nΩ\r\n你好\n\n"), Some("Ω\r\n你好\n\n"));
    }
}
