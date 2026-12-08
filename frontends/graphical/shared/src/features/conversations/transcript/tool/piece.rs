//! Display-only pieces from the `show` tool: table, card, progress and chart.
//! Choices and forms are answered in the question card instead.
use crate::primitives::controls::Anchor;
use dioxus::prelude::*;
use kanto_contracts::runs::pieces::{ChartKind, Link, Piece, Series};
use kanto_frontend_shared::conversations::pieces::{
    number_text, numeric_columns, progress_fraction, ChartScale,
};

const SERIES_FILL: [&str; 2] = ["bg-kanto-accent", "bg-kanto-secondary"];
const SERIES_STROKE: [&str; 2] = ["var(--kanto-accent)", "var(--kanto-text-secondary)"];

#[component]
pub(super) fn PieceCard(piece: Piece) -> Element {
    let name = piece.title();
    let body = match &piece {
        Piece::Table { columns, rows, .. } => {
            rsx! { PieceTable { columns: columns.clone(), rows: rows.clone() } }
        }
        Piece::Card { body, link, .. } => {
            rsx! { CardBody { body: body.clone(), link: link.clone() } }
        }
        Piece::Progress { label, value, max } => {
            rsx! { ProgressBar { label: label.clone(), value: *value, max: *max } }
        }
        Piece::Chart {
            chart,
            labels,
            series,
            ..
        } => rsx! { PieceChart { chart: *chart, labels: labels.clone(), series: series.clone() } },
        Piece::Choices { .. } | Piece::Form { .. } => rsx! {},
    };
    rsx! {
        article { class: "tool-message min-w-0 space-y-3 rounded-lg border border-kanto-border p-3", aria_label: name,
            if let Some(heading) = piece.heading() {
                p { class: "text-sm font-medium text-kanto-primary [overflow-wrap:anywhere]", "{heading}" }
            }
            {body}
        }
    }
}

#[component]
fn PieceTable(columns: Vec<String>, rows: Vec<Vec<String>>) -> Element {
    let numeric = numeric_columns(&columns, &rows);
    let align = |column: usize| {
        if numeric[column] {
            "text-right tabular-nums"
        } else {
            "text-left"
        }
    };
    let head = |column: usize| {
        format!("border-b border-kanto-border px-3 py-1.5 text-xs font-medium text-kanto-secondary [overflow-wrap:anywhere] {}", align(column))
    };
    let cell = |column: usize| {
        format!("border-b border-kanto-border/60 px-3 py-1.5 align-top whitespace-pre-wrap text-kanto-primary [overflow-wrap:anywhere] {}", align(column))
    };
    rsx! {
        div { class: "-mx-1 overflow-x-auto px-1",
            table { class: "w-full border-collapse text-[13px]",
                thead {
                    tr {
                        for (column, name) in columns.iter().enumerate() {
                            th { scope: "col", class: head(column), "{name}" }
                        }
                    }
                }
                tbody {
                    for row in rows.iter() {
                        tr {
                            for (column, text) in row.iter().enumerate() {
                                td { class: cell(column), "{text}" }
                            }
                        }
                    }
                }
            }
        }
        if rows.is_empty() {
            p { class: "text-xs text-kanto-muted", "No rows." }
        }
    }
}

#[component]
fn CardBody(body: String, link: Option<Link>) -> Element {
    rsx! {
        if !body.trim().is_empty() {
            p { class: "whitespace-pre-wrap text-sm text-kanto-secondary [overflow-wrap:anywhere]", "{body}" }
        }
        if let Some(link) = link.filter(Link::is_web) {
            Anchor { class: "inline-block min-h-8 text-sm text-kanto-link no-underline hover:underline focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11 [overflow-wrap:anywhere]",
                href: link.url.clone(), target: "_blank", rel: "noreferrer noopener",
                {link.label.clone().filter(|label| !label.trim().is_empty()).unwrap_or_else(|| link.url.clone())}
            }
        }
    }
}

#[component]
fn ProgressBar(label: String, value: f64, max: f64) -> Element {
    let percent = (progress_fraction(value, max) * 100.0).round();
    let (shown, limit) = (number_text(value), number_text(max));
    rsx! {
        div { class: "space-y-1.5",
            div { class: "flex items-baseline justify-between gap-3 text-sm text-kanto-primary",
                span { class: "min-w-0 [overflow-wrap:anywhere]", "{label}" }
                span { class: "shrink-0 tabular-nums text-kanto-secondary", "{percent}%" }
            }
            div { class: "h-2 w-full overflow-hidden rounded-full bg-kanto-hover", role: "progressbar", "aria-label": "{label}",
                "aria-valuemin": "0", "aria-valuemax": "{max}", "aria-valuenow": "{value}",
                div { class: "h-full rounded-full bg-kanto-accent", style: "width: {percent}%" }
            }
            if max != 100.0 {
                p { class: "text-xs tabular-nums text-kanto-muted", "{shown} of {limit}" }
            }
        }
    }
}

#[component]
fn PieceChart(chart: ChartKind, labels: Vec<String>, series: Vec<Series>) -> Element {
    let scale = ChartScale::new(&series);
    rsx! {
        div { class: "flex flex-wrap gap-x-4 gap-y-1 text-xs text-kanto-secondary",
            for (index, item) in series.iter().enumerate() {
                span { class: "inline-flex items-center gap-1.5",
                    span { class: format!("inline-block size-2.5 rounded-sm {}", SERIES_FILL[index]), "aria-hidden": "true" }
                    "{item.name}"
                }
            }
        }
        match chart {
            ChartKind::Bar => rsx! { BarChart { labels: labels.clone(), series: series.clone(), scale } },
            ChartKind::Line => rsx! { LineChart { labels: labels.clone(), series: series.clone(), scale } },
        }
        details { class: "text-xs text-kanto-muted",
            summary { class: "min-h-8 cursor-pointer py-1 focus-visible:outline-2 focus-visible:outline-kanto-accent max-[768px]:min-h-11", "Chart values" }
            div { class: "overflow-x-auto",
                table { class: "w-full border-collapse text-xs",
                    thead {
                        tr {
                            th { scope: "col", class: "px-2 py-1 text-left font-medium" }
                            for item in series.iter() {
                                th { scope: "col", class: "px-2 py-1 text-right font-medium", "{item.name}" }
                            }
                        }
                    }
                    tbody {
                        for (index, label) in labels.iter().enumerate() {
                            tr {
                                th { scope: "row", class: "px-2 py-1 text-left font-normal [overflow-wrap:anywhere]", "{label}" }
                                for item in series.iter() {
                                    td { class: "px-2 py-1 text-right tabular-nums", {number_text(item.values[index])} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A bar grows from the zero mark, to the right for positive values and to the left for negative.
fn bar_style(scale: &ChartScale, value: f64) -> String {
    let (from, to) = scale.bar_span(value);
    format!(
        "left: {:.1}%; width: {:.1}%",
        from * 100.0,
        (to - from) * 100.0
    )
}

#[component]
fn BarChart(labels: Vec<String>, series: Vec<Series>, scale: ChartScale) -> Element {
    rsx! {
        div { class: "space-y-2", role: "img", "aria-label": "Bar chart",
            for (index, label) in labels.iter().enumerate() {
                div { class: "grid grid-cols-[minmax(3rem,7rem)_minmax(0,1fr)] items-center gap-x-3",
                    span { class: "text-xs text-kanto-secondary [overflow-wrap:anywhere]", "{label}" }
                    div { class: "min-w-0 space-y-1",
                        for (position, item) in series.iter().enumerate() {
                            div { class: "flex items-center gap-2",
                                div { class: "relative h-2.5 min-w-0 flex-1 overflow-hidden rounded-full bg-kanto-hover",
                                    div { class: format!("absolute inset-y-0 rounded-full {}", SERIES_FILL[position]), style: bar_style(&scale, item.values[index]) }
                                }
                                span { class: "w-14 shrink-0 text-right text-xs tabular-nums text-kanto-secondary", {number_text(item.values[index])} }
                            }
                        }
                    }
                }
            }
        }
    }
}

const PLOT_LEFT: f64 = 40.0;
const PLOT_RIGHT: f64 = 312.0;
const PLOT_TOP: f64 = 10.0;
const PLOT_BOTTOM: f64 = 110.0;

#[component]
fn LineChart(labels: Vec<String>, series: Vec<Series>, scale: ChartScale) -> Element {
    let count = labels.len();
    let x = |index: usize| {
        if count == 1 {
            (PLOT_LEFT + PLOT_RIGHT) / 2.0
        } else {
            PLOT_LEFT + (PLOT_RIGHT - PLOT_LEFT) * index as f64 / (count - 1) as f64
        }
    };
    let y = |value: f64| PLOT_BOTTOM - (PLOT_BOTTOM - PLOT_TOP) * scale.fraction(value);
    // Show about six labels so they never run into each other.
    let step = count.div_ceil(6).max(1);
    let grid: Vec<(f64, String)> = [0.0, 0.5, 1.0]
        .into_iter()
        .map(|fraction| {
            let value = scale.low + (scale.high - scale.low) * fraction;
            (y(value), number_text(value))
        })
        .collect();
    let lines: Vec<(String, Vec<(String, String)>)> = series
        .iter()
        .map(|item| {
            let points: Vec<(String, String)> = item
                .values
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("{:.1}", x(i)), format!("{:.1}", y(*v))))
                .collect();
            let path = points
                .iter()
                .map(|(px, py)| format!("{px},{py}"))
                .collect::<Vec<_>>()
                .join(" ");
            (path, points)
        })
        .collect();
    let axis = format!("{PLOT_LEFT}");
    let axis_end = format!("{PLOT_RIGHT}");
    let tick_x = format!("{}", PLOT_LEFT - 6.0);
    rsx! {
        // The app styles every svg as a 16px icon; this one is a chart, so it takes its own size and no stroke.
        // Axis text is in viewBox units, so the chart stops at its drawn size instead of growing its labels.
        svg { class: "h-auto w-full text-kanto-muted", style: "max-width:320px", view_box: "0 0 320 136", role: "img", "aria-label": "Line chart",
            for (height, tick) in grid {
                line { x1: axis.clone(), x2: axis_end.clone(), y1: "{height}", y2: "{height}", stroke: "var(--kanto-border)", stroke_width: "1" }
                text { x: tick_x.clone(), y: format!("{}", height + 3.5), text_anchor: "end", font_size: "10", fill: "currentColor", stroke: "none", "{tick}" }
            }
            for (position, (path, points)) in lines.into_iter().enumerate() {
                polyline {
                    fill: "none", stroke: SERIES_STROKE[position], stroke_width: "2", stroke_linejoin: "round", stroke_linecap: "round",
                    stroke_dasharray: if position == 1 { "5 3" } else { "none" },
                    points: path,
                }
                for (px, py) in points {
                    circle { cx: px, cy: py, r: "3", fill: SERIES_STROKE[position], stroke: "none" }
                }
            }
            for (index, label) in labels.iter().enumerate().filter(|(i, _)| i % step == 0) {
                text {
                    x: format!("{:.1}", x(index)), y: "128", font_size: "10", fill: "currentColor", stroke: "none",
                    text_anchor: if index == 0 && count > 1 { "start" } else if index + step >= count && count > 1 { "end" } else { "middle" },
                    {short(label)}
                }
            }
        }
    }
}

fn short(label: &str) -> String {
    let mut shown: String = label.chars().take(10).collect();
    if label.chars().count() > 10 {
        shown.push('…');
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn render(piece: serde_json::Value) -> String {
        let piece: Piece = serde_json::from_value(piece).unwrap();
        let mut dom =
            VirtualDom::new_with_props(|piece: Piece| rsx! { PieceCard { piece } }, piece);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn table_aligns_number_columns_and_scrolls_sideways() {
        let html = render(
            json!({"kind":"table","title":"Fruit","columns":["Name","Qty"],
            "rows":[["Apple",3],["Pear",12]]}),
        );
        for text in [
            "Fruit",
            "Name",
            "Qty",
            "Apple",
            "Pear",
            ">12<",
            "overflow-x-auto",
            "scope=\"col\"",
        ] {
            assert!(html.contains(text), "{html}");
        }
        assert_eq!(html.matches("text-right tabular-nums").count(), 3, "{html}");
    }

    #[test]
    fn card_shows_title_body_and_a_safe_link_only() {
        let html = render(json!({"kind":"card","title":"Docs","body":"Read the guide",
            "link":{"url":"https://example.com/guide","label":"Open guide"}}));
        for text in [
            "Docs",
            "Read the guide",
            "Open guide",
            "href=\"https://example.com/guide\"",
            "noreferrer",
        ] {
            assert!(html.contains(text), "{html}");
        }
        // The contract rejects other schemes, and the card refuses them too.
        let html = render(json!({"kind":"card","title":"x","link":{"url":"javascript:alert(1)"}}));
        assert!(!html.contains("href"), "{html}");
    }

    #[test]
    fn progress_reports_its_value_to_assistive_technology() {
        let html = render(json!({"kind":"progress","label":"Upload","value":30,"max":120}));
        for text in [
            "Upload",
            "25%",
            "role=\"progressbar\"",
            "aria-valuenow=\"30\"",
            "aria-valuemax=\"120\"",
            "30 of 120",
            "width: 25%",
        ] {
            assert!(html.contains(text), "{html}");
        }
    }

    #[test]
    fn bar_chart_scales_to_the_largest_value_and_lists_its_values() {
        let html = render(
            json!({"kind":"chart","type":"bar","title":"Sales","labels":["Q1","Q2"],
            "series":[{"name":"2025","values":[50,100]},{"name":"2026","values":[25,75]}]}),
        );
        for text in [
            "Sales",
            "Q1",
            "Q2",
            "2025",
            "2026",
            "width: 50.0%",
            "width: 100.0%",
            "width: 25.0%",
            "width: 75.0%",
            "Chart values",
        ] {
            assert!(html.contains(text), "{html}");
        }
    }

    #[test]
    fn line_chart_draws_one_polyline_per_series() {
        let html = render(
            json!({"kind":"chart","type":"line","labels":["Jan","Feb","Mar"],
            "series":[{"name":"A","values":[1,3,2]},{"name":"B","values":[2,2,2]}]}),
        );
        assert_eq!(html.matches("<polyline").count(), 2, "{html}");
        assert_eq!(html.matches("<circle").count(), 6, "{html}");
        for text in ["Jan", "Mar", "role=\"img\"", "stroke-dasharray=\"5 3\""] {
            assert!(html.contains(text), "{html}");
        }
        // A single point still draws.
        let html = render(
            json!({"kind":"chart","type":"line","labels":["Only"],"series":[{"name":"A","values":[4]}]}),
        );
        assert!(html.contains("<circle") && html.contains("Only"), "{html}");
    }
}
