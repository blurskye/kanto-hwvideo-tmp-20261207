//! Display-only `show` pieces drawn with text: aligned table columns, block-character
//! bars and sparklines. Choices and forms are drawn by the question card.
use super::*;
use kanto_contracts::runs::pieces::{ChartKind, Piece, Series};
use kanto_frontend_shared::conversations::pieces::{
    number_text, numeric_columns, progress_fraction, ChartScale,
};
use unicode_width::UnicodeWidthStr;

const MAX_COLUMN: usize = 28;
const MAX_LABEL: usize = 14;
const BAR_WIDTH: usize = 24;
const PROGRESS_WIDTH: usize = 20;
const BAR_GLYPH: [char; 2] = ['█', '▒'];
const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub(super) fn render(b: &Block, piece: &Piece) -> Vec<SourceLine> {
    lines(piece)
        .iter()
        .flat_map(|text| text.split('\n'))
        .enumerate()
        .map(|(line, text)| SourceLine {
            anchor: SourceAnchor {
                block: b.id.0,
                line,
                byte: 0,
            },
            line: Line::from(display_text(text)),
            layout: SourceLayout::Plain,
        })
        .collect()
}

/// The piece as plain text lines.
pub(super) fn lines(piece: &Piece) -> Vec<String> {
    let mut out: Vec<String> = piece.heading().map(str::to_owned).into_iter().collect();
    match piece {
        Piece::Table { columns, rows, .. } => out.extend(table(columns, rows)),
        Piece::Card { body, link, .. } => {
            out.extend(body.lines().map(str::to_owned));
            if let Some(link) = link.as_ref().filter(|link| link.is_web()) {
                out.push(
                    match link.label.as_deref().filter(|l| !l.trim().is_empty()) {
                        Some(label) => format!("{label}: {}", link.url),
                        None => link.url.clone(),
                    },
                );
            }
        }
        Piece::Progress { label, value, max } => {
            let fraction = progress_fraction(*value, *max);
            let filled = (fraction * PROGRESS_WIDTH as f64).round() as usize;
            out.push(format!(
                "{label}  [{}{}] {}%",
                "█".repeat(filled),
                "░".repeat(PROGRESS_WIDTH - filled),
                (fraction * 100.0).round()
            ));
            if *max != 100.0 {
                out.push(format!("{} of {}", number_text(*value), number_text(*max)));
            }
        }
        Piece::Chart {
            chart,
            labels,
            series,
            ..
        } => out.extend(match chart {
            ChartKind::Bar => bars(labels, series),
            ChartKind::Line => sparklines(labels, series),
        }),
        // Drawn by the question card.
        Piece::Choices { .. } | Piece::Form { .. } => {}
    }
    out
}

fn cell_text(text: &str) -> String {
    // Transcript layout wraps these source lines to the viewport. Never discard
    // a cell or label's tail before that layout can make it reachable.
    text.replace('\n', " ")
}

fn pad(text: &str, width: usize, right: bool) -> String {
    let gap = " ".repeat(width.saturating_sub(text.width()));
    if right {
        format!("{gap}{text}")
    } else {
        format!("{text}{gap}")
    }
}

fn table(columns: &[String], rows: &[Vec<String>]) -> Vec<String> {
    let numeric = numeric_columns(columns, rows);
    let widths: Vec<usize> = (0..columns.len())
        .map(|c| {
            rows.iter()
                .map(|row| row[c].width())
                .chain([columns[c].width()])
                .max()
                .unwrap_or(0)
                .min(MAX_COLUMN)
        })
        .collect();
    let row = |cells: Vec<&String>| {
        cells
            .iter()
            .enumerate()
            .map(|(c, cell)| pad(&cell_text(cell), widths[c], numeric[c]))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    let mut out = vec![row(columns.iter().collect())];
    out.push(
        widths
            .iter()
            .map(|w| "─".repeat(*w))
            .collect::<Vec<_>>()
            .join("  "),
    );
    out.extend(rows.iter().map(|r| row(r.iter().collect())));
    if rows.is_empty() {
        out.push("No rows.".into());
    }
    out
}

fn bars(labels: &[String], series: &[Series]) -> Vec<String> {
    let scale = ChartScale::new(series);
    let label_width = labels
        .iter()
        .map(|l| l.width())
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL);
    let mut out = vec![series
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{} {}", BAR_GLYPH[i], s.name))
        .collect::<Vec<_>>()
        .join("   ")];
    for (index, label) in labels.iter().enumerate() {
        for (position, item) in series.iter().enumerate() {
            let value = item.values[index];
            let (from, to) = scale.bar_span(value);
            let start = (from * BAR_WIDTH as f64).round() as usize;
            let end = (((to * BAR_WIDTH as f64).round() as usize)
                .max(start + usize::from(to > from)))
            .min(BAR_WIDTH);
            let name = if position == 0 {
                cell_text(label)
            } else {
                String::new()
            };
            out.push(format!(
                "{}  {}{}{} {}",
                pad(&name, label_width, false),
                " ".repeat(start),
                BAR_GLYPH[position].to_string().repeat(end - start),
                " ".repeat(BAR_WIDTH - end),
                number_text(value)
            ));
        }
    }
    out
}

fn sparklines(labels: &[String], series: &[Series]) -> Vec<String> {
    let scale = ChartScale::new(series);
    let name_width = series
        .iter()
        .map(|s| s.name.width())
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL);
    let mut out: Vec<String> = series
        .iter()
        .map(|item| {
            let spark: String = item
                .values
                .iter()
                .map(|v| LEVELS[(scale.fraction(*v) * 7.0).round() as usize])
                .collect();
            let low = item.values.iter().copied().fold(f64::INFINITY, f64::min);
            let high = item
                .values
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            format!(
                "{}  {spark}  min {} · max {}",
                pad(&cell_text(&item.name), name_width, false),
                number_text(low),
                number_text(high)
            )
        })
        .collect();
    if let (Some(first), Some(last)) = (labels.first(), labels.last()) {
        out.push(format!(
            "{}  {} → {}  ({} points, scale {} to {})",
            " ".repeat(name_width),
            cell_text(first),
            cell_text(last),
            labels.len(),
            number_text(scale.low),
            number_text(scale.high)
        ));
    }
    out
}

#[cfg(test)]
mod tests;
