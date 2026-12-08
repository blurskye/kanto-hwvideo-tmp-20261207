use super::*;
use crate::tui::theme;
use ratatui::{
    backend::TestBackend, layout::Rect, text::Span, widgets::Paragraph, Frame, Terminal,
};

fn render(draw: impl FnOnce(&mut Frame<'_>)) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
    terminal.draw(draw).unwrap().buffer.clone()
}

fn row(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..40).map(|x| buffer[(x, y)].symbol()).collect()
}

#[test]
fn pane_keeps_titles_inside_the_border() {
    let buf = render(|f| {
        f.render_widget(
            pane(40, "Settings", Some("1 changed"), true, false),
            f.area(),
        )
    });
    let top = row(&buf, 0);
    assert!(top.starts_with("╭─ Settings ─") && top.ends_with(" 1 changed ─╮"));
}

#[test]
fn section_head_leaves_a_gap_before_the_rule() {
    let buf =
        render(|f| f.render_widget(Paragraph::new(section_head("Startup", 40, false)), f.area()));
    assert!(row(&buf, 0).starts_with("Startup ──"));
}

#[test]
fn list_row_paints_selection_and_preserves_the_trailing_value() {
    let buf = render(|f| {
        list_row(
            f,
            Rect::new(0, 0, 40, 2),
            "Open with",
            Some("When Kanto opens"),
            Span::raw("Last chat"),
            true,
            false,
            false,
        );
        list_row(
            f,
            Rect::new(0, 2, 40, 2),
            "New chats",
            None,
            Span::raw("Workspace"),
            false,
            true,
            false,
        );
    });
    assert!(row(&buf, 0).starts_with("▌ Open with") && row(&buf, 0).ends_with("Last chat "));
    assert!(row(&buf, 1).starts_with("▌ When Kanto opens"));
    assert!(row(&buf, 2).starts_with("▎ New chats"));
    assert_eq!(buf[(39, 1)].bg, theme::SELECTED);
}

#[test]
fn focused_input_keeps_the_same_box_and_fills_the_right_gutter() {
    let mut editor = crate::tui::editor::Editor::default();
    editor.set("2");
    let buf = render(|f| {
        let mut rows = SettingsRows::default();
        rows.field("Model attempts", &editor, true, false);
        rows.field("Tool calls", &editor, false, false);
        rows.draw(f, f.area(), Rect::default(), &[], false, false);
    });
    let width = buf.area.width;
    let focused = &buf.content[..usize::from(width)];
    let unfocused = &buf.content[usize::from(width)..2 * usize::from(width)];
    let start = unfocused
        .iter()
        .position(|cell| cell.bg == theme::INPUT)
        .unwrap();
    let gutter = focused.len() - 1;
    assert_eq!(focused[0].symbol(), "▌");
    assert_eq!(focused[0].fg, theme::ACCENT);
    assert!(focused[..start]
        .iter()
        .all(|cell| cell.bg == theme::SELECTED));
    assert_eq!(focused[start].symbol(), "▏");
    assert_eq!(focused[start + 1].symbol(), "2");
    for (active, idle) in focused[start..gutter].iter().zip(&unfocused[start..gutter]) {
        assert_eq!(active.symbol(), idle.symbol());
        assert_eq!(active.fg, idle.fg);
        assert_eq!(active.bg, theme::SELECTED);
        assert_eq!(idle.bg, theme::INPUT);
    }
    assert_eq!(focused[gutter].symbol(), " ");
    assert_eq!(unfocused[gutter].symbol(), " ");
    assert_eq!(focused[gutter].bg, theme::SELECTED);
    assert_eq!(unfocused[gutter].bg, theme::BG);
}

#[test]
fn toggle_has_distinct_on_and_off_marks() {
    let buf = render(|f| {
        f.render_widget(toggle(true, false), Rect::new(0, 0, 40, 1));
        f.render_widget(toggle(false, false), Rect::new(0, 1, 40, 1));
    });
    assert!(row(&buf, 0).starts_with("[✓] On") && row(&buf, 1).starts_with("[ ] Off"));
}

#[test]
fn dropdown_value_keeps_its_padding_and_arrow() {
    let buf = render(|f| f.render_widget(dropdown_value("This machine", false), f.area()));
    assert!(row(&buf, 0).starts_with(" This machine  ▾ "));
}

#[test]
fn segmented_draws_dividers_between_options() {
    let buf = render(|f| {
        f.render_widget(
            Paragraph::new(segmented(&["A", "B", "C"], 1, true)),
            f.area(),
        )
    });
    assert!(row(&buf, 0).starts_with(" A │ B │ C "));
}

#[test]
fn chip_pads_the_label() {
    let buf = render(|f| f.render_widget(chip("Workspace", None, false), f.area()));
    assert!(row(&buf, 0).starts_with(" Workspace "));
}

#[test]
fn hint_footer_drops_whole_hints_in_rank_order() {
    let hints = [
        ("Tab section", 3),
        ("Enter change", 0),
        ("/ search", 1),
        ("Esc close", 0),
    ];
    let buf = render(|f| {
        f.render_widget(Paragraph::new(hint_footer(&hints, 40, false)), f.area());
        f.render_widget(
            Paragraph::new(hint_footer(&hints, 17, false)),
            Rect::new(0, 1, 40, 1),
        );
    });
    assert_eq!(
        row(&buf, 0).trim_end(),
        "Enter change · / search · Esc close"
    );
    assert_eq!(row(&buf, 1).trim_end(), "Enter change · …");
}

#[test]
fn toast_pads_text_inside_a_rounded_border() {
    let buf = render(|f| f.render_widget(toast("Saved", theme::ACCENT, false), f.area()));
    assert!(row(&buf, 0).starts_with("╭─"));
    assert!(row(&buf, 1).starts_with("│ Saved") && row(&buf, 1).ends_with('│'));
    assert!(row(&buf, 3).ends_with('╯'));
}
