//! Finding a patch chunk's old lines in a file, forgivingly. Models copy text
//! with the wrong indentation, trailing spaces, curly quotes or the read tool's
//! line numbers; each of those still finds the one place the model meant.
use super::{patch::Chunk, MAX_EDIT_BYTES};
use anyhow::{bail, Result};

type Normalize = fn(&str) -> String;

/// Each level compares lines through a normalizer; the first level that finds
/// the lines wins, so exact text always beats a looser match.
const LEVELS: [(&str, Normalize); 4] = [
    ("", |s| s.to_owned()),
    ("ignoring trailing spaces", |s| s.trim_end().to_owned()),
    ("ignoring indentation", |s| s.trim().to_owned()),
    ("ignoring quote and dash styles", |s| typography(s.trim())),
];

fn typography(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{00A0}' => ' ',
            c => c,
        })
        .collect()
}

static NUMBER: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^\s*\d+(: |\t|:$)").expect("valid pattern"));

/// `file_read` prefixes lines with `12: `. When every non-blank old line has
/// that prefix, the chunk without the prefixes is worth a try. New lines lose
/// theirs when they all have one, or when they are copied context.
fn without_line_numbers(old: &[String], new: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let numbered = |lines: &[String]| {
        lines.iter().any(|l| !l.trim().is_empty())
            && lines
                .iter()
                .filter(|l| !l.trim().is_empty())
                .all(|l| NUMBER.is_match(l))
    };
    if !numbered(old) {
        return None;
    }
    let strip = |l: &String| NUMBER.replace(l, "").into_owned();
    let all_new = numbered(new);
    let new = new
        .iter()
        .map(|l| {
            if all_new || old.contains(l) {
                strip(l)
            } else {
                l.clone()
            }
        })
        .collect();
    Some((old.iter().map(strip).collect(), new))
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Shift explicit new lines by the difference between written and actual indentation.
fn reindent(
    new: &[String],
    context: &std::collections::HashMap<usize, usize>,
    written: &str,
    actual: &str,
) -> Result<Vec<String>> {
    let (have, want) = (indent(written), indent(actual));
    if have == want {
        return Ok(new.to_vec());
    }
    let mut bytes = 0usize;
    new.iter()
        .enumerate()
        .map(|(index, line)| {
            if context.contains_key(&index) || line.trim().is_empty() {
                return Ok(line.clone());
            }
            let rest = line.strip_prefix(have).unwrap_or_else(|| line.trim_start());
            // Bound expansion before allocation; publication counts exact endings below.
            bytes = bytes
                .saturating_add(want.len())
                .saturating_add(bare(rest).len());
            anyhow::ensure!(
                bytes <= MAX_EDIT_BYTES,
                "Edit exceeds the 512 KiB file limit after re-indentation."
            );
            Ok(format!("{want}{rest}"))
        })
        .collect()
}

/// File lines keep a `\r` from a CRLF ending; comparisons ignore it.
fn bare(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// Where `seq` starts at or after `from`. An end-of-file chunk only fits at the end.
fn find(
    lines: &[String],
    seq: &[String],
    from: usize,
    norm: Normalize,
    eof: bool,
) -> Option<usize> {
    if seq.is_empty() || seq.len() > lines.len() {
        return None;
    }
    let target: Vec<String> = seq.iter().map(|s| norm(bare(s))).collect();
    let fits = |k: usize| {
        lines[k..k + seq.len()]
            .iter()
            .zip(&target)
            .all(|(a, b)| norm(bare(a)) == *b)
    };
    let end = lines.len() - seq.len();
    if eof {
        return (end >= from && fits(end)).then_some(end);
    }
    (from.min(end + 1)..=end).find(|&k| fits(k))
}

/// What happened to one file: its new text, the 1-based line ranges that
/// changed, and notes on any loose matching.
pub struct Applied {
    pub text: String,
    pub ranges: Vec<(usize, usize)>,
    pub notes: Vec<&'static str>,
}

/// Applies the chunks in order. Each line keeps its own ending, so a file
/// with mixed LF and CRLF lines stays that way; a replacement line takes the
/// ending of the line at its position, an added one that of its neighbour.
pub fn apply(text: &str, chunks: &[Chunk], path: &str) -> Result<Applied> {
    let mut terminated: Vec<bool> = text
        .split_inclusive('\n')
        .map(|l| l.ends_with('\n'))
        .collect();
    let mut lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|l| l.strip_suffix('\n').unwrap_or(l).to_owned())
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut notes = Vec::new();
    let mut pos = 0;
    for (n, chunk) in chunks.iter().enumerate() {
        let mut context: std::collections::HashMap<usize, usize> =
            chunk.context.iter().copied().collect();
        if !chunk.anchor.is_empty() {
            let anchor = [chunk.anchor.clone()];
            let found = [pos, 0].iter().find_map(|&from| {
                LEVELS
                    .iter()
                    .find_map(|(_, norm)| find(&lines, &anchor, from, *norm, false))
            });
            let k = found.ok_or_else(|| {
                anyhow::anyhow!(
                    "{path}: could not find anchor {:?} for change {}.",
                    chunk.anchor,
                    n + 1
                )
            })?;
            pos = k + 1;
        }
        let (at, old, new) = if chunk.old.is_empty() {
            // Only added lines: after the anchor when there is one, else at the end.
            let at = if chunk.anchor.is_empty() {
                lines.len()
            } else {
                pos
            };
            (at, Vec::new(), chunk.new.clone())
        } else {
            // The text as written first, then without copied line numbers,
            // each also without a trailing blank line.
            let mut tries = vec![(chunk.old.clone(), chunk.new.clone(), None, None)];
            if let Some((old, new)) = without_line_numbers(&chunk.old, &chunk.new) {
                tries.push((old, new, Some("line numbers removed"), None));
            }
            let trailing_context = chunk
                .context
                .iter()
                .find_map(|&(new, old)| (old + 1 == chunk.old.len()).then_some(new));
            if let Some(blank) = trailing_context {
                for i in 0..tries.len() {
                    let (mut old, mut new, note, _) = tries[i].clone();
                    if old.len() > 1 && old.last().is_some_and(|l| l.trim().is_empty()) {
                        old.pop();
                        new.remove(blank);
                        tries.push((old, new, note, Some(blank)));
                    }
                }
            }
            // An explicit anchor is a location constraint, not a search hint.
            let starts = if chunk.anchor.is_empty() {
                vec![pos, 0]
            } else {
                vec![pos]
            };
            let found = starts.iter().find_map(|&from| {
                tries.iter().find_map(|(old, new, note, blank)| {
                    LEVELS.iter().enumerate().find_map(|(level, (_, norm))| {
                        find(&lines, old, from, *norm, chunk.end_of_file)
                            .map(|k| (k, level, old, new, *note, *blank))
                    })
                })
            });
            let Some((k, level, old, new, note, blank)) = found else {
                bail!(
                    "{path}: could not find the lines of change {} (the '-' and context lines).\n{}",
                    n + 1,
                    closest(&lines, &chunk.old, path)
                );
            };
            notes.extend(note);
            if level > 0 {
                notes.push(LEVELS[level].0);
            }
            if let Some(blank) = blank {
                context = context
                    .into_iter()
                    .filter(|&(new, _)| new != blank)
                    .map(|(new, old)| (new - (new > blank) as usize, old))
                    .collect();
            }
            let new = if level >= 2 {
                let shifted = reindent(new, &context, &old[0], bare(&lines[k]))?;
                if shifted != *new {
                    notes.push("new text re-indented");
                }
                shifted
            } else {
                new.clone()
            };
            (k, old.clone(), new)
        };
        let removed = old.len();
        let neighbour = lines
            .get(at)
            .or_else(|| at.checked_sub(1).and_then(|k| lines.get(k)))
            .is_some_and(|l| l.ends_with('\r'));
        let endings: Vec<bool> = lines[at..at + removed]
            .iter()
            .map(|l| l.ends_with('\r'))
            .collect();
        // A context line keeps its own ending; a changed line takes the ending
        // of the old line at its place.
        let mut positions = std::collections::HashMap::<&str, Vec<usize>>::new();
        for (i, line) in old.iter().enumerate() {
            positions.entry(bare(line).trim()).or_default().push(i);
        }
        let mut next = 0;
        let mut new_terminated = Vec::with_capacity(new.len());
        let new: Vec<String> = new
            .iter()
            .enumerate()
            .map(|(new_index, l)| {
                if let Some(&old_index) = context.get(&new_index).filter(|&&old| old < removed) {
                    new_terminated.push(terminated[at + old_index]);
                    next = old_index + 1;
                    return lines[at + old_index].clone();
                }
                new_terminated.push(
                    new_index + 1 < new.len()
                        || at + removed < lines.len()
                        || terminated.last().copied().unwrap_or(true),
                );
                let same = positions.get(bare(l).trim()).and_then(|indices| {
                    indices.get(indices.partition_point(|&i| i < next)).copied()
                });
                let crlf = match same {
                    Some(i) => {
                        next = i + 1;
                        endings[i]
                    }
                    None => {
                        let ending = endings
                            .get(next)
                            .or(endings.last())
                            .copied()
                            .unwrap_or(neighbour);
                        next += 1;
                        ending
                    }
                };
                if crlf {
                    format!("{}\r", bare(l))
                } else {
                    bare(l).to_owned()
                }
            })
            .collect();
        let added = new.len();
        if added > 0 && at > 0 {
            terminated[at - 1] = true;
        }
        let remaining_bytes: usize = lines[..at]
            .iter()
            .zip(&terminated[..at])
            .chain(
                lines[at + removed..]
                    .iter()
                    .zip(&terminated[at + removed..]),
            )
            .map(|(line, &terminated)| line.len() + terminated as usize)
            .sum();
        let added_bytes: usize = new
            .iter()
            .zip(&new_terminated)
            .map(|(line, &terminated)| line.len() + terminated as usize)
            .sum();
        anyhow::ensure!(
            remaining_bytes.saturating_add(added_bytes) <= MAX_EDIT_BYTES,
            "Edit exceeds the 512 KiB file limit."
        );
        lines.splice(at..at + removed, new);
        terminated.splice(at..at + removed, new_terminated);
        let delta = added as isize - removed as isize;
        for range in &mut ranges {
            if range.0 > at + 1 {
                range.0 = range.0.saturating_add_signed(delta);
                range.1 = range.1.saturating_add_signed(delta);
            }
        }
        ranges.push((at + 1, at + added.max(1)));
        pos = at + added;
    }
    notes.dedup();
    let mut text = String::new();
    for (line, terminated) in lines.iter().zip(terminated) {
        text.push_str(line);
        if terminated {
            text.push('\n');
        }
    }
    Ok(Applied {
        text,
        ranges,
        notes,
    })
}

/// The file region most like `old`, with its line numbers and the lines that differ.
fn closest(lines: &[String], old: &[String], path: &str) -> String {
    let size = old.len().max(1);
    let wanted: Vec<String> = old.iter().map(|l| typography(l.trim())).collect();
    let score = |k: usize| {
        lines[k..(k + size).min(lines.len())]
            .iter()
            .zip(&wanted)
            .filter(|(a, b)| !b.is_empty() && typography(bare(a).trim()) == **b)
            .count()
    };
    let best = (0..lines.len()).max_by_key(|&k| (score(k), std::cmp::Reverse(k)));
    let Some(best) = best.filter(|&k| score(k) > 0) else {
        return format!("None of those lines are in {path} ({} lines). Read the file and copy the lines from it.", lines.len());
    };
    let region = &lines[best..(best + size).min(lines.len())];
    let shown: Vec<String> = region
        .iter()
        .take(40)
        .enumerate()
        .map(|(i, l)| format!("{}: {}", best + i + 1, bare(l)))
        .collect();
    let differ: Vec<String> = old
        .iter()
        .zip(region)
        .filter(|(a, b)| a.as_str() != bare(b))
        .take(10)
        .map(|(a, b)| format!("- {a}\n+ {}", bare(b)))
        .collect();
    format!(
        "Closest text in {path}, lines {}-{}:\n{}\nLines that differ (- yours, + file):\n{}",
        best + 1,
        best + region.len(),
        shown.join("\n"),
        differ.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }
    fn after(text: &str, chunks: &[Chunk]) -> String {
        apply(text, chunks, "f").unwrap().text
    }
    fn chunk(anchor: &str, old: &str, new: &str) -> Chunk {
        Chunk {
            anchor: anchor.into(),
            old: lines(old),
            new: lines(new),
            context: Vec::new(),
            end_of_file: false,
        }
    }

    #[test]
    fn approximate_context_keeps_actual_bytes() {
        let file = "    label = \"don’t\"  \r\n    return 1\n";
        let ops = crate::projects::edits::patch::parse(
            "*** Update File: f\n     label = \"don't\"\n-    return 1\n+    return 2\n*** End Patch",
        )
        .unwrap();
        let crate::projects::edits::patch::PatchOp::Update { chunks, .. } = &ops[0] else {
            panic!("update")
        };
        assert_eq!(
            apply(file, chunks, "f").unwrap().text,
            "    label = \"don’t\"  \r\n    return 2\n"
        );
        let ops =
            crate::projects::edits::patch::parse("*** Update File: f\n  a\n-b\n+c\n*** End Patch")
                .unwrap();
        let crate::projects::edits::patch::PatchOp::Update { chunks, .. } = &ops[0] else {
            panic!("update")
        };
        assert_eq!(apply("a  \nb\n", chunks, "f").unwrap().text, "a  \nc\n");
    }

    #[test]
    fn exact_match_wins_and_reports_the_changed_range() {
        let done = apply("a\nb\nc\n", &[chunk("", "b", "B\nB2")], "f").unwrap();
        assert_eq!(done.text, "a\nB\nB2\nc\n");
        assert_eq!(done.ranges, [(2, 3)]);
        assert!(done.notes.is_empty());
    }

    #[test]
    fn keeps_each_lines_ending_and_a_missing_final_newline() {
        assert_eq!(
            after("a\r\nb\nc", &[chunk("", "a", "A\nA2")]),
            "A\r\nA2\r\nb\nc"
        );
        assert_eq!(after("a\r\nb\nc", &[chunk("", "c", "C")]), "a\r\nb\nC");
    }

    #[test]
    fn consecutive_replacements_keep_mixed_line_endings() {
        for (old, new, expected) in [
            ("a\nb", "A\nB", "A\r\nB\n"),
            ("a\nb", "A\nB\nC", "A\r\nB\nC\n"),
            ("a\nb\nc", "A\nB", "A\r\nB\n"),
        ] {
            let file = if old.ends_with('c') {
                "a\r\nb\nc\r\n"
            } else {
                "a\r\nb\n"
            };
            assert_eq!(after(file, &[chunk("", old, new)]), expected);
        }
    }

    #[test]
    fn forgives_indentation_spaces_quotes_and_copied_numbers() {
        let file = "def f():\n    if x:\n        say(\"hi\")  \n    return\n";
        let done = apply(
            file,
            &[chunk(
                "",
                "if x:\n    say(\"hi\")",
                "if y:\n    say(\"hi\")",
            )],
            "f",
        )
        .unwrap();
        assert_eq!(
            lines(&done.text)[1..3],
            lines("    if y:\n        say(\"hi\")")
        );
        assert!(done.notes.contains(&"new text re-indented"));
        let text = after(
            file,
            &[chunk(
                "",
                "        say(\u{201C}hi\u{201D})",
                "        say('yo')",
            )],
        );
        assert_eq!(lines(&text)[2], "        say('yo')");
        let done = apply(file, &[chunk("", "4:     return", "4:     return 1")], "f").unwrap();
        assert_eq!(lines(&done.text)[3], "    return 1");
        assert!(done.notes.contains(&"line numbers removed"));
    }

    #[test]
    fn anchors_pick_the_right_copy_and_place_insertions() {
        let file = "def a():\n    x = 1\ndef b():\n    x = 1\n";
        assert_eq!(
            after(file, &[chunk("def b():", "    x = 1", "    x = 2")]),
            "def a():\n    x = 1\ndef b():\n    x = 2\n"
        );
        assert_eq!(
            lines(&after(file, &[chunk("def a():", "", "    y = 0")]))[1],
            "    y = 0"
        );
        assert_eq!(
            after(file, &[chunk("", "", "def c():\n    pass")])
                .lines()
                .last()
                .unwrap(),
            "    pass"
        );
    }

    #[test]
    fn explicit_anchors_cannot_be_ignored_or_search_backwards() {
        assert!(apply("old\n", &[chunk("missing", "", "inserted")], "f").is_err());
        assert!(apply("old\nlater\nother\n", &[chunk("later", "old", "new")], "f").is_err());
    }

    #[test]
    fn literal_text_and_the_cursor_come_before_looser_guesses() {
        // A trailing-space match after the anchor beats an exact one before it.
        let file = "def a():\n    x = 1\ndef b():\n    x = 1  \n";
        assert_eq!(
            lines(&after(file, &[chunk("def b():", "    x = 1", "    x = 2")]))[1],
            "    x = 1"
        );
        // Text that looks numbered is matched as written first.
        assert_eq!(
            after("1: old\nold\n", &[chunk("", "1: old", "1: new")]),
            "1: new\nold\n"
        );
        // Numbered context loses its numbers; an unnumbered added line stays.
        assert_eq!(
            after(
                "alpha\nbeta\n",
                &[chunk("", "1: alpha\n2: beta", "1: alpha\ngamma")]
            ),
            "alpha\ngamma\n"
        );
        // Blank context picks the occurrence followed by a blank line.
        let blank = Chunk {
            old: vec!["x".into(), String::new()],
            new: vec!["y".into(), String::new()],
            context: vec![(1, 1)],
            ..chunk("", "", "")
        };
        assert_eq!(
            after("x\nnot-blank\nx\n\n", &[blank]),
            "x\nnot-blank\ny\n\n"
        );
    }

    #[test]
    fn end_of_file_chunks_match_only_at_the_end_and_endings_stay_per_line() {
        let mut eof = chunk("", "old", "new");
        eof.end_of_file = true;
        assert!(apply("old\nkeep\n", &[eof.clone()], "f").is_err());
        assert_eq!(after("keep\nold\n", &[eof]), "keep\nnew\n");
        assert_eq!(
            after("a\r\nb\nc\n", &[chunk("", "a\nb\nc", "a\nB\nc")]),
            "a\r\nB\nc\n"
        );
        assert_eq!(
            after("a\r\nb\nc\r\n", &[chunk("", "a\nb\nc", "a\nc")]),
            "a\r\nc\r\n"
        );
        let removed_blank = Chunk {
            old: vec!["x".into(), " ".into()],
            new: vec!["y".into(), String::new()],
            ..chunk("", "", "")
        };
        assert!(apply("x\n", &[removed_blank], "f").is_err());
        // Keep the explicit addition on either side of the missing context.
        for index in [1, 2] {
            let missing_context = Chunk {
                old: vec!["x".into(), String::new()],
                new: vec!["y".into(), String::new(), String::new()],
                context: vec![(index, 1)],
                ..chunk("", "", "")
            };
            assert_eq!(after("x\n", &[missing_context]), "y\n\n");
        }
    }

    #[test]
    fn indentation_expansion_is_rejected_before_allocating_output() {
        let text = format!("{}x\n", " ".repeat(200_000));
        let change = chunk("", "x", &"y\n".repeat(100_000));
        let error = apply(&text, &[change], "f").err().unwrap();
        assert!(error.to_string().contains("512 KiB"));
    }

    #[test]
    fn chunk_application_rejects_oversized_output() {
        let text = "a\n".repeat(120_000);
        let change = chunk("", "", &"b\n".repeat(150_000));
        assert!(apply(&text, &[change], "f").is_err());
    }

    #[test]
    fn large_wholesale_replacement_is_linear() {
        let old = "x\n".repeat(60_000);
        let new = "y\n".repeat(60_000);
        assert_eq!(after(&old, &[chunk("", &old, &new)]), new);
    }

    #[test]
    fn parsed_context_preserves_actual_quotes_indentation_and_endings() {
        for (text, patch, expected) in [
            (
                "label = \"hi\"\nvalue = 1\n",
                "*** Update File: f\n@@\n label = “hi”\n-value = 1\n+value = 2\n*** End Patch",
                "label = \"hi\"\nvalue = 2\n",
            ),
            (
                "    keep  \r\n    old\r\n",
                "*** Update File: f\n@@\n keep\n-old\n+new\n*** End Patch",
                "    keep  \r\n    new\r\n",
            ),
        ] {
            let ops = crate::projects::edits::patch::parse(patch).unwrap();
            let crate::projects::edits::patch::PatchOp::Update { chunks, .. } = &ops[0] else {
                panic!()
            };
            assert_eq!(after(text, chunks), expected);
        }
    }

    #[test]
    fn removing_unterminated_last_line_preserves_preceding_newline() {
        assert_eq!(after("keep\nremove", &[chunk("", "remove", "")]), "keep\n");
        assert_eq!(
            after("keep\r\nremove", &[chunk("", "remove", "")]),
            "keep\r\n"
        );
    }

    #[test]
    fn a_miss_shows_the_closest_lines() {
        let error = apply(
            "alpha = 1\nbeta = 2\ngamma = 3\n",
            &[chunk("", "beta = 20\ngamma = 3", "x")],
            "cfg.py",
        )
        .err()
        .unwrap()
        .to_string();
        assert!(error.contains("lines 2-3"), "{error}");
        assert!(error.contains("- beta = 20\n+ beta = 2"), "{error}");
    }
}
