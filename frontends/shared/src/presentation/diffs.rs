//! One pure line-diff core shared by graphical and terminal frontends.
//!
//! The small-input path computes a longest common subsequence and, on a tie
//! between removing and adding, prefers the removal so replacements keep the
//! familiar before-then-after order. Empty inputs and inputs whose table would
//! exceed [`MAX_LCS_CELLS`] take the explicit bounded fallback:
//! the longest common prefix and suffix stay `Context` and the changed middle
//! is emitted as `Remove*` followed by `Add*`. The fallback never reorders
//! unrelated lines to manufacture context.
//!
//! A missing/empty `before` means the earlier content is unknown, so the core
//! reports only additions for the new content (`Context`/`Add`, never a
//! fabricated `Remove`). Callers render their own layout and large-file
//! omission messaging on top of these ops.

/// How many cells the LCS table may hold before the bounded fallback runs.
pub const MAX_LCS_CELLS: usize = 1_000_000;

/// One line-level edit operation. Each variant carries the full line text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineOp {
    Context(String),
    Remove(String),
    Add(String),
}

/// Line diff with an explicit bounded fallback for large inputs.
pub fn line_diff(before: &[String], after: &[String]) -> Vec<LineOp> {
    line_diff_preview(before, after).ops
}

/// Line operations and whether they came from the coarse prefix/suffix fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineDiff {
    pub ops: Vec<LineOp>,
    pub approximate: bool,
}

/// Compute a display diff and retain whether its counts can overstate changes.
pub fn line_diff_preview(before: &[String], after: &[String]) -> LineDiff {
    let width = after.len().saturating_add(1);
    let cells = before.len().saturating_add(1).saturating_mul(width);
    if before.is_empty() || after.is_empty() {
        return LineDiff {
            ops: bounded_line_diff(before, after),
            approximate: false,
        };
    }
    if cells > MAX_LCS_CELLS {
        return LineDiff {
            ops: bounded_line_diff(before, after),
            approximate: true,
        };
    }
    let mut lengths = vec![0u32; cells];
    for old in (0..before.len()).rev() {
        for new in (0..after.len()).rev() {
            lengths[old * width + new] = if before[old] == after[new] {
                lengths[(old + 1) * width + new + 1] + 1
            } else {
                lengths[(old + 1) * width + new].max(lengths[old * width + new + 1])
            };
        }
    }
    let mut ops = Vec::new();
    let (mut old, mut new) = (0usize, 0usize);
    while old < before.len() && new < after.len() {
        if before[old] == after[new] {
            ops.push(LineOp::Context(before[old].clone()));
            old += 1;
            new += 1;
        } else if lengths[(old + 1) * width + new] >= lengths[old * width + new + 1] {
            ops.push(LineOp::Remove(before[old].clone()));
            old += 1;
        } else {
            ops.push(LineOp::Add(after[new].clone()));
            new += 1;
        }
    }
    ops.extend(before[old..].iter().cloned().map(LineOp::Remove));
    ops.extend(after[new..].iter().cloned().map(LineOp::Add));
    LineDiff {
        ops,
        approximate: false,
    }
}

/// Bounded fallback used when the LCS table would be too large.
///
/// The common prefix and suffix are emitted as `Context` with no overlap; the
/// remaining before lines are `Remove` and the remaining after lines are
/// `Add`, so callers never see a line counted as both common and changed.
pub fn bounded_line_diff(before: &[String], after: &[String]) -> Vec<LineOp> {
    let mut prefix = 0usize;
    while prefix < before.len() && prefix < after.len() && before[prefix] == after[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < before.len().saturating_sub(prefix)
        && suffix < after.len().saturating_sub(prefix)
        && before[before.len() - suffix - 1] == after[after.len() - suffix - 1]
    {
        suffix += 1;
    }
    before[..prefix]
        .iter()
        .cloned()
        .map(LineOp::Context)
        .chain(
            before[prefix..before.len().saturating_sub(suffix)]
                .iter()
                .cloned()
                .map(LineOp::Remove),
        )
        .chain(
            after[prefix..after.len().saturating_sub(suffix)]
                .iter()
                .cloned()
                .map(LineOp::Add),
        )
        .chain(
            after[after.len().saturating_sub(suffix)..]
                .iter()
                .cloned()
                .map(LineOp::Context),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn context(ops: &[LineOp]) -> Vec<&str> {
        ops.iter()
            .filter_map(|op| match op {
                LineOp::Context(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn identical_inputs_are_all_context() {
        let before = lines(&["alpha", "beta", "gamma"]);
        assert!(line_diff(&before, &before)
            .iter()
            .all(|op| matches!(op, LineOp::Context(_))));
        assert_eq!(line_diff(&before, &before).len(), 3);
        assert!(bounded_line_diff(&before, &before)
            .iter()
            .all(|op| matches!(op, LineOp::Context(_))));
    }

    #[test]
    fn empty_inputs_have_no_operations() {
        assert!(line_diff(&[], &[]).is_empty());
        assert!(bounded_line_diff(&[], &[]).is_empty());
    }

    #[test]
    fn unknown_before_reports_only_additions() {
        let after = lines(&["first", "second"]);
        assert_eq!(
            line_diff(&[], &after),
            vec![LineOp::Add("first".into()), LineOp::Add("second".into())]
        );
        assert_eq!(line_diff(&[], &after), bounded_line_diff(&[], &after));
        assert!(!line_diff(&[], &after)
            .iter()
            .any(|op| matches!(op, LineOp::Remove(_))));
    }

    #[test]
    fn missing_after_reports_only_removals() {
        let before = lines(&["first", "second"]);
        assert_eq!(
            line_diff(&before, &[]),
            vec![
                LineOp::Remove("first".into()),
                LineOp::Remove("second".into())
            ]
        );
    }

    #[test]
    fn replacements_keep_removals_before_additions() {
        let before = lines(&["keep", "old", "tail"]);
        let after = lines(&["keep", "new", "tail"]);
        assert_eq!(
            line_diff(&before, &after),
            vec![
                LineOp::Context("keep".into()),
                LineOp::Remove("old".into()),
                LineOp::Add("new".into()),
                LineOp::Context("tail".into()),
            ]
        );
    }

    #[test]
    fn unicode_lines_are_compared_as_whole_lines() {
        let before = lines(&["café", "日本語の行", "naïve"]);
        let after = lines(&["café", "日本語の行!", "naïve"]);
        assert_eq!(
            line_diff(&before, &after),
            vec![
                LineOp::Context("café".into()),
                LineOp::Remove("日本語の行".into()),
                LineOp::Add("日本語の行!".into()),
                LineOp::Context("naïve".into()),
            ]
        );
        assert_eq!(
            bounded_line_diff(&before, &after),
            line_diff(&before, &after)
        );
    }

    #[test]
    fn large_inputs_take_fallback_and_preserve_common_edges() {
        let before: Vec<String> = (0..1_100).map(|line| format!("line {line}")).collect();
        let mut after = before.clone();
        after[1_098] = "line changed".into();
        assert!(before.len() * after.len() > MAX_LCS_CELLS);
        let LineDiff { ops, approximate } = line_diff_preview(&before, &after);
        assert!(approximate);
        assert_eq!(context(&ops).len(), 1_099);
        assert_eq!(ops.len(), 1_101);
        assert_eq!(ops[0], LineOp::Context("line 0".into()));
        assert_eq!(ops[1_098], LineOp::Remove("line 1098".into()));
        assert_eq!(ops[1_099], LineOp::Add("line changed".into()));
        assert_eq!(ops[1_100], LineOp::Context("line 1099".into()));
    }

    #[test]
    fn large_inputs_without_common_lines_degrade_to_full_replace() {
        let before: Vec<String> = (0..1_100).map(|line| format!("old {line}")).collect();
        let after: Vec<String> = (0..1_100).map(|line| format!("new {line}")).collect();
        let ops = line_diff(&before, &after);
        assert_eq!(ops.len(), 2_200);
        assert!(ops[..1_100]
            .iter()
            .all(|op| matches!(op, LineOp::Remove(_))));
        assert!(ops[1_100..].iter().all(|op| matches!(op, LineOp::Add(_))));
    }

    #[test]
    fn fallback_prefix_never_duplicates_as_suffix() {
        let before = lines(&["x", "x", "x"]);
        let after = lines(&["x"]);
        assert_eq!(
            bounded_line_diff(&before, &after),
            vec![
                LineOp::Context("x".into()),
                LineOp::Remove("x".into()),
                LineOp::Remove("x".into()),
            ]
        );
        assert_eq!(
            bounded_line_diff(&after, &before),
            vec![
                LineOp::Context("x".into()),
                LineOp::Add("x".into()),
                LineOp::Add("x".into()),
            ]
        );
    }
}
