use super::*;
use ratatui::{backend::TestBackend, Terminal};

#[test]
fn command_picker_has_square_border_and_search_count_with_scoped_detail() {
    let rows = [
        OverlayRow {
            label: "Open workspace",
            detail: "Selected chat only",
            available: true,
            group: "",
            trailing: "",
        },
        OverlayRow {
            label: "Unavailable action",
            detail: "Permission denied",
            available: false,
            group: "",
            trailing: "",
        },
    ];
    let projection = OverlayProjection {
        title: "Commands",
        query: "",
        searchable: true,
        rows: &rows,
        selected: 1,
        placeholder: "Search…",
        count: Some((2, 2)),
        empty: None,
        action_error: None,
        hints: &[("Enter select · Esc back", 0)],
        footer: None,
    };
    let mut terminal = Terminal::new(TestBackend::new(52, 18)).unwrap();
    terminal
        .draw(|frame| draw_overlay(frame, frame.area(), &projection, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    for (x, y, symbol) in [(0, 0, "┌"), (51, 0, "┐"), (0, 17, "└"), (51, 17, "┘")] {
        assert_eq!(buffer[(x, y)].symbol(), symbol);
    }
    let text = buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(text.contains("Search…") && text.contains("2/2") && text.contains("Permission denied"));
    assert!(text.contains("Unavailable action") && !text.contains("(unavailable)"));
    assert!(!text.contains("Choose an action") && !text.contains("Results"));
    assert!(buffer
        .content
        .iter()
        .any(|cell| cell.symbol() == "▌" && cell.bg == theme::SELECTED));
}

#[test]
fn source_picker_retains_paths_and_no_color_selection_without_a_fake_search() {
    let rows = [OverlayRow {
        label: "src/greeting.rs — after",
        detail: "Exact captured source",
        available: true,
        group: "",
        trailing: "",
    }];
    let projection = OverlayProjection {
        title: "Copy source",
        query: "",
        searchable: false,
        rows: &rows,
        selected: 0,
        placeholder: "Search…",
        count: Some((2, 2)),
        empty: None,
        action_error: None,
        hints: &[("Enter copy · Esc cancel", 0)],
        footer: None,
    };
    let mut terminal = Terminal::new(TestBackend::new(60, 16)).unwrap();
    terminal
        .draw(|frame| draw_overlay(frame, frame.area(), &projection, true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = buffer
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert!(text.contains("src/greeting.rs — after") && text.contains("Exact captured source"));
    assert!(!text.contains("Search") && !text.contains("Choose an action"));
    assert!(buffer
        .content
        .iter()
        .all(|cell| cell.fg == ratatui::style::Color::Reset
            && cell.bg == ratatui::style::Color::Reset));
    assert!(buffer
        .content
        .iter()
        .any(|cell| cell.modifier.contains(Modifier::REVERSED)));
}

#[test]
fn tiny_picker_geometry_keeps_its_paint_inside_the_bounded_surface() {
    let rows = [OverlayRow {
        label: "café 世界",
        detail: "Missing authority",
        available: false,
        group: "",
        trailing: "",
    }];
    for width in 1..=20 {
        for height in 1..=16 {
            for searchable in [false, true] {
                let p = OverlayProjection {
                    title: "Commands",
                    query: "界",
                    searchable,
                    rows: &rows,
                    selected: 0,
                    placeholder: "Search…",
                    count: Some((2, 2)),
                    empty: None,
                    action_error: None,
                    hints: &[("Esc back", 0)],
                    footer: None,
                };
                let area = Rect::new(2, 2, width, height);
                let mut terminal = Terminal::new(TestBackend::new(width + 4, height + 4)).unwrap();
                terminal
                    .draw(|frame| {
                        frame.render_widget(
                            Paragraph::new("X".repeat((width + 4) as usize)),
                            Rect::new(0, 0, width + 4, 1),
                        );
                        draw_overlay(frame, area, &p, true);
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                for x in 0..width + 4 {
                    assert_eq!(buffer[(x, 0)].symbol(), "X");
                }
                for y in 1..height + 4 {
                    for x in 0..width + 4 {
                        if !area.contains((x, y).into()) {
                            assert_eq!(buffer[(x, y)].symbol(), " ");
                        }
                    }
                }
            }
        }
    }
}
