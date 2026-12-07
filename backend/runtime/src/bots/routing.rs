//! Which bots a message in a group chat is for. A name after `@` addresses that bot;
//! the bots answer in the order they are first named.
use anyhow::{ensure, Result};
use kanto_contracts::bots::Bot;

/// The ids of the member bots `text` mentions by name, in order of first mention.
/// Names can contain spaces and ASCII case differences are ignored. The longest
/// match wins unless it is ambiguous. An `@` inside a word mentions nobody.
pub(crate) fn mentioned(text: &str, members: &[Bot]) -> Result<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for (at, _) in text.match_indices('@') {
        let starts_word = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if !starts_word {
            continue;
        }
        let rest = &text[at + 1..];
        let mut best: Option<(&Bot, usize)> = None;
        let mut ambiguous = false;
        for bot in members {
            let name = bot.name.trim();
            if !names(rest, name) {
                continue;
            }
            match best {
                Some((_, length)) if length > name.len() => {}
                Some((_, length)) if length == name.len() => ambiguous = true,
                _ => {
                    best = Some((bot, name.len()));
                    ambiguous = false;
                }
            }
        }
        ensure!(
            !ambiguous,
            "More than one bot matches that mention. Use a distinct bot name."
        );
        if let Some((bot, _)) = best {
            if !found.contains(&bot.id) {
                found.push(bot.id.clone());
            }
        }
    }
    Ok(found)
}

/// Whether `rest` begins with `name`, and the name ends there rather than inside a word.
fn names(rest: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let Some(head) = rest.get(..name.len()) else {
        return false;
    };
    (head == name || head.eq_ignore_ascii_case(name))
        && rest[name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str, name: &str) -> Bot {
        Bot {
            memory: kanto_contracts::memory::MemoryLayers::BOTH,
            id: id.into(),
            name: name.into(),
            icon: String::new(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: "coding".into(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
            engine: Default::default(),
            ask_first: vec![kanto_contracts::bots::BotScope::Commands],
            tag: None,
            browser: false,
            secrets: Vec::new(),

            projects: Default::default(),
            revision: 1,
            created_at: 0,
        }
    }

    fn members() -> Vec<Bot> {
        vec![bot("a", "Ada"), bot("b", "Grace Hopper"), bot("c", "Grace")]
    }

    #[test]
    fn mentions_come_back_in_the_order_they_were_written() {
        assert_eq!(
            mentioned("@Grace Hopper then @ada please", &members()).unwrap(),
            ["b", "a"]
        );
    }

    #[test]
    fn the_longest_name_wins_and_a_bot_answers_once() {
        assert_eq!(
            mentioned("@grace hopper and @Grace", &members()).unwrap(),
            ["b", "c"]
        );
        assert_eq!(
            mentioned("@Grace Hopper @grace hopper", &members()).unwrap(),
            ["b"]
        );
        assert_eq!(mentioned("@Ada @Ada @ada", &members()).unwrap(), ["a"]);

        let mut same_name = members();
        same_name.push(bot("d", "grace"));
        assert!(mentioned("@Grace", &same_name).is_err());
        assert_eq!(mentioned("@Grace Hopper", &same_name).unwrap(), ["b"]);
    }

    #[test]
    fn no_mention_addresses_nobody() {
        for text in [
            "hello team",
            "mail ada@Ada.dev",
            "@Adam is not Ada",
            "@",
            "@Nobody",
        ] {
            assert!(mentioned(text, &members()).unwrap().is_empty());
        }
    }

    #[test]
    fn punctuation_ends_a_name() {
        assert_eq!(
            mentioned("(@Ada), @Grace.", &members()).unwrap(),
            ["a", "c"]
        );
    }
}
