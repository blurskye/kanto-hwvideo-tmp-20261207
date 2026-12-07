//! Choose the narrowest active capture, with a stable name tie-break.
use kanto_contracts::projects::language::SyntaxSpan;
use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};

pub fn captured_parts<'a>(
    text: &str,
    offset: usize,
    spans: impl IntoIterator<Item = &'a SyntaxSpan>,
    extra_cuts: impl IntoIterator<Item = usize>,
) -> Vec<(Range<usize>, Option<&'a str>)> {
    let mut cuts = vec![0, text.len()];
    cuts.extend(
        extra_cuts
            .into_iter()
            .filter(|&cut| text.is_char_boundary(cut)),
    );
    let mut captures = Vec::new();
    for span in spans {
        let start = (span.range.start as usize)
            .saturating_sub(offset)
            .min(text.len());
        let end = (span.range.end as usize)
            .saturating_sub(offset)
            .min(text.len());
        if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
            cuts.extend([start, end]);
            captures.push((
                start,
                end,
                span.range.end - span.range.start,
                span.capture.as_str(),
            ));
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    captures.sort_unstable_by_key(|capture| capture.0);

    let mut captures = captures.into_iter().peekable();
    let mut active = BinaryHeap::new();
    cuts.windows(2)
        .map(|pair| {
            let (start, end) = (pair[0], pair[1]);
            while captures.peek().is_some_and(|capture| capture.0 <= start) {
                let (_, to, width, name) = captures.next().unwrap();
                active.push(Reverse((width, name, to)));
            }
            while active
                .peek()
                .is_some_and(|Reverse((_, _, to))| *to <= start)
            {
                active.pop();
            }
            (start..end, active.peek().map(|Reverse((_, name, _))| *name))
        })
        .collect()
}
