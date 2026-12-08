//! Readable views of tool results whose recorded output carries a fixed header.
//!
//! `command_run` records `<outcome JSON>\n<note>\nstdout:\n<out>\nstderr:\n<err>`
//! and `file_read` records `Read file, lines A-B. <next>.\n` followed by
//! `N: line` rows. Both shapes come from the backend renderers; anything that
//! does not match them exactly returns `None` so the caller keeps the raw text.

use kanto_contracts::tools::project::{CommandOutcome, ReadFile};

/// The note the supervisor writes when a command settled normally.
pub const SETTLED_NOTE: &str = "Process tree settled. Project writes, if any, remain applied.";

/// A command's own output, without the supervisor header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandText {
    pub stdout: String,
    pub stderr: String,
    /// A supervisor note other than the ordinary settled one.
    pub note: Option<String>,
}

impl CommandText {
    /// What the command printed: stdout, then stderr when there is any.
    #[must_use]
    pub fn shown(&self) -> String {
        match (self.stdout.is_empty(), self.stderr.is_empty()) {
            (_, true) => self.stdout.clone(),
            (true, false) => self.stderr.clone(),
            (false, false) => {
                let mut text = self.stdout.clone();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&self.stderr);
                text
            }
        }
    }
}

/// Splits a recorded `command_run` output. The first line must be exactly the
/// typed outcome the presentation carries.
#[must_use]
pub fn command_text(raw: &str, outcome: &CommandOutcome) -> Option<CommandText> {
    let (note, stdout, stderr) = outcome.rendered_streams(raw)?;
    let note = (note != SETTLED_NOTE && !note.trim().is_empty()).then(|| note.to_owned());
    Some(CommandText {
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        note,
    })
}

/// One page of a `file_read` result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPage {
    /// Line number of the first source line.
    pub first_line: u64,
    /// The exact file text of this page.
    pub source: String,
    /// The file goes on past this page.
    pub more: bool,
}

/// Parses a recorded `file_read` page. Every row must carry the next line
/// number, so the source is the file text exactly.
#[must_use]
pub fn read_page(raw: &str) -> Option<ReadPage> {
    let rest = raw.strip_prefix("Read file, ")?;
    if rest == "0 lines. EOF." {
        return Some(ReadPage {
            first_line: 1,
            source: String::new(),
            more: false,
        });
    }
    let (header, body) = rest.split_once('\n')?;
    let header = header.strip_prefix("lines ")?;
    let (range, next) = header.split_once(". ")?;
    let (first, last) = range.split_once('-')?;
    let first: u64 = first.parse().ok()?;
    let last: u64 = last.parse().ok()?;
    let after_last = last.checked_add(1)?;
    let more = next != "EOF.";
    if more {
        let offset: u64 = next
            .strip_prefix("More content: file_read with the same path and offset=")?
            .strip_suffix('.')?
            .parse()
            .ok()?;
        if offset != after_last {
            return None;
        }
    }
    let span = last.checked_sub(first)?;
    if !(1..=ReadFile::MAX_OFFSET).contains(&first) || span >= u64::from(ReadFile::MAX_LINES) {
        return None;
    }
    let mut source = String::with_capacity(body.len());
    let mut number = first;
    for row in body.split_inclusive('\n') {
        if number >= after_last {
            return None;
        }
        let prefix = format!("{number}: ");
        let line = row.strip_prefix(&prefix)?;
        if line.is_empty() {
            return None;
        }
        source.push_str(line);
        number = number.checked_add(1)?;
    }
    (number == after_last).then_some(ReadPage {
        first_line: first,
        source,
        more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::tools::project::CommandStatus;

    fn outcome(stdout: &str) -> CommandOutcome {
        CommandOutcome {
            scope: "kanto-command-1".into(),
            status: CommandStatus::Exited,
            exit_code: Some(0),
            signal: None,
            stdout_bytes: stdout.len() as u64,
            stderr_bytes: 0,
            output_lossy: false,
            output_truncated: false,
            cleanup_confirmed: true,
        }
    }

    fn recorded(outcome: &CommandOutcome, note: &str, stdout: &str, stderr: &str) -> String {
        format!(
            "{}\n{note}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            serde_json::to_string(outcome).unwrap()
        )
    }

    #[test]
    fn command_output_drops_the_supervisor_header_and_settled_note() {
        let stdout = "a1b2c3 Add the guard\nd4e5f6 Test it\n";
        let facts = outcome(stdout);
        let text = command_text(&recorded(&facts, SETTLED_NOTE, stdout, ""), &facts).unwrap();
        assert_eq!(text.shown(), stdout);
        assert_eq!(text.note, None);
    }

    #[test]
    fn command_output_keeps_a_marker_printed_by_the_command() {
        let stdout = "before\nstderr:\nafter";
        let facts = CommandOutcome {
            stderr_bytes: 4,
            ..outcome(stdout)
        };
        let text = command_text(
            &recorded(&facts, "Partial output retained.", stdout, "oops"),
            &facts,
        )
        .unwrap();
        assert_eq!(text.stdout, stdout);
        assert_eq!(text.stderr, "oops");
        assert_eq!(text.note.as_deref(), Some("Partial output retained."));
        assert_eq!(text.shown(), "before\nstderr:\nafter\noops");
    }

    #[test]
    fn lossy_output_uses_both_rendered_lengths_or_stays_raw() {
        let stdout = "old � stdout";
        let stderr = "stderr:\nerr";
        let facts = CommandOutcome {
            output_lossy: true,
            stderr_bytes: stderr.len() as u64,
            ..outcome(stdout)
        };
        let raw = recorded(&facts, "Partial command output", stdout, stderr);
        let text = command_text(&raw, &facts).unwrap();
        assert_eq!(
            (text.stdout.as_str(), text.stderr.as_str()),
            (stdout, stderr)
        );

        let old = CommandOutcome {
            stdout_bytes: facts.stdout_bytes - 2,
            ..facts.clone()
        };
        assert!(command_text(&recorded(&old, SETTLED_NOTE, stdout, stderr), &old).is_none());
        assert!(command_text(&recorded(&facts, SETTLED_NOTE, stdout, "err"), &facts).is_none());
    }

    #[test]
    fn command_output_needs_the_matching_outcome() {
        let facts = outcome("x");
        let other = outcome("xy");
        assert!(command_text(&recorded(&other, SETTLED_NOTE, "xy", ""), &facts).is_none());
        assert!(command_text("{\"scope\":1}\nno streams", &facts).is_none());
    }

    #[test]
    fn read_page_returns_the_exact_source() {
        let page = read_page("Read file, lines 1-3. EOF.\n1: # Sample\n2: \r\n3: last").unwrap();
        assert_eq!(page.first_line, 1);
        assert_eq!(page.source, "# Sample\n\r\nlast");
        assert!(!page.more);
        let more = read_page(
            "Read file, lines 40-41. More content: file_read with the same path and offset=42.\n40: a\n41: b\n",
        )
        .unwrap();
        assert_eq!(
            (more.first_line, more.source.as_str(), more.more),
            (40, "a\nb\n", true)
        );
        assert_eq!(read_page("Read file, 0 lines. EOF.").unwrap().source, "");
    }

    #[test]
    fn read_page_rejects_rows_that_do_not_follow_the_numbers() {
        assert!(read_page("Read file, lines 1-2. EOF.\n1: a\n3: b").is_none());
        assert!(read_page("Read file, lines 1-3. EOF.\n1: a\n2: b").is_none());
        assert!(read_page(
            "Read file, lines 18446744073709551615-18446744073709551615. EOF.\n18446744073709551615: a",
        ).is_none());
        assert!(read_page("Read file, lines 0-0. EOF.\n0: a").is_none());
        assert!(read_page("Something else").is_none());
    }
}
