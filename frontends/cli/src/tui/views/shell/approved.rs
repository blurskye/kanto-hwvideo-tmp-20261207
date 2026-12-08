//! Approved-shell rendering contracts. TestBackend fixtures, not actual-pixel evidence.
use super::*;
use crate::tui::{editor::Editor, events::TabId};
use ratatui::{backend::TestBackend, style::Color, Terminal};

fn projection(editor: &Editor, no_color: bool) -> ShellProjection<'_> {
    ShellProjection {
        mode: ShellMode::Active,
        focus: FocusTarget::Composer,
        no_color,
        tabs: &[],
        editor,
        question: None,
        transcript: &[],
        reading: ReadingPosition::FollowLatest,
        scroll_rows: 0,
        status: "idle",
        agent: Some("Build"),
        model: "Example model",
        effort: Some("low"),
        title: "",
        project: "",
        usage: None,
        status_mode: "CHAT",
        running_count: 0,
        access: "Workspace write",
        machine: "",
        attachments: 0,
        activity: "",
        fresh: &[],
        overlay: None,
        pinned: &[],
    }
}
fn user(text: &str, line: usize, first: bool, last: bool) -> SourceLine {
    SourceLine {
        anchor: SourceAnchor {
            block: 7,
            line,
            byte: 0,
        },
        line: Line::from(text.to_owned()),
        layout: SourceLayout::UserText { first, last },
    }
}
fn visible(buffer: &ratatui::buffer::Buffer) -> String {
    buffer.content.iter().map(|cell| cell.symbol()).collect()
}
fn neutral(buffer: &ratatui::buffer::Buffer) {
    assert!(buffer
        .content
        .iter()
        .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset));
}

#[test]
fn global_tabs_use_filled_selection_and_canvas_gaps_with_retained_indicators() {
    let editor = Editor::default();
    let tabs = [
        TabProjection {
            id: TabId(9),
            title: "Review greeting",
            selected: true,
            indicator: "dirty",
        },
        TabProjection {
            id: TabId(20),
            title: "Research",
            selected: false,
            indicator: "live",
        },
    ];
    for no_color in [false, true] {
        let mut p = projection(&editor, no_color);
        p.tabs = &tabs;
        let mut terminal = Terminal::new(TestBackend::new(80, 3)).unwrap();
        terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), no_color);
                draw_tabs(frame, Rect::new(0, 0, 80, 1), &p, false, |id| {
                    (id == TabId(20)).then_some((RowStatus::Working, RowStatus::Working.glyph()))
                });
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = visible(buffer);
        assert!(text.contains("▎Review greeting •") && text.contains("Research ◐"));
        let research = text[..text.find("Research").unwrap()].chars().count() as u16;
        let gap = research - 2;
        assert_eq!(buffer[(gap, 0)].symbol(), " ");
        if no_color {
            neutral(buffer);
            assert!(buffer[(0, 0)]
                .modifier
                .contains(Modifier::BOLD | Modifier::REVERSED));
            assert!(!buffer[(gap, 0)].modifier.contains(Modifier::REVERSED));
            assert!(!buffer[(research, 0)].modifier.contains(Modifier::REVERSED));
        } else {
            assert_eq!(buffer[(0, 0)].bg, TAB_ACTIVE);
            assert_eq!(buffer[(gap - 1, 0)].bg, TAB_ACTIVE);
            assert_eq!(buffer[(gap, 0)].bg, TAB_STRIP);
            assert_eq!(buffer[(research, 0)].bg, TAB_STRIP);
        }
    }
}

#[test]
fn overflow_keeps_selected_owner_and_tiny_status_glyph_visible() {
    let editor = Editor::default();
    let tabs = (0..9)
        .map(|index| TabProjection {
            id: TabId(index),
            title: if index == 8 {
                "Selected 界 owner"
            } else {
                "Other"
            },
            selected: index == 8,
            indicator: if index == 8 { "starting" } else { "" },
        })
        .collect::<Vec<_>>();
    let mut p = projection(&editor, false);
    p.tabs = &tabs;
    for width in [1, 2, 7, 20, 42, 56] {
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|frame| draw_tabs(frame, frame.area(), &p, false, |_| None))
            .unwrap();
        let text = visible(terminal.backend().buffer());
        assert!(
            text.contains('◐'),
            "selected owner's actual status survives width {width}"
        );
        if let Some(title) = match width {
            20 => Some("▎Selected 界 … ◐"),
            56 => Some("▎Selected 界 owner ◐"),
            _ => None,
        } {
            assert!(
                text.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .contains(title),
                "{text}"
            );
        }
        assert_eq!(p.tabs[8].id, TabId(8));
    }
}

#[test]
fn user_surface_has_an_accent_while_composer_keeps_its_padding() {
    let editor = Editor::default();
    let lines = [
        user("Review café and 界.", 0, true, false),
        user("Keep the source.", 1, false, true),
    ];
    for no_color in [false, true] {
        let p = projection(&editor, no_color);
        let mut terminal = Terminal::new(TestBackend::new(48, 24)).unwrap();
        let g =
            ShellGeometry::with_notice_rows(Rect::new(0, 0, 48, 24), ShellMode::Active, false, 0);
        let area = Rect::new(2, 1, 44, 2);
        // The completed frame includes wide-glyph continuation styles. TestBackend
        // only records emitted cells; it does not emulate their physical coverage.
        let completed = terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), no_color);
                draw_rows(
                    frame,
                    area,
                    area,
                    wrap_source_lines(&lines, area.width).into_iter(),
                    Rect::default(),
                    no_color,
                );
                draw_composer(frame, g, &p);
            })
            .unwrap();
        let buffer = completed.buffer;
        assert!(
            !visible(buffer).contains('▎'),
            "surfaces must not add decorative stripes"
        );
        for y in area.y..area.bottom() {
            assert_eq!(buffer[(area.x, y)].symbol(), "▌");
            assert_eq!(buffer[(area.x + 1, y)].symbol(), " ");
            let text = (area.x..area.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>();
            assert!(!text.contains("You"));
            assert_ne!(text.trim(), "▌");
            if !no_color {
                for x in area.x..area.right() {
                    assert_eq!(buffer[(x, y)].bg, RAISED);
                }
                assert_eq!(buffer[(area.right(), y)].bg, GROUND);
            }
        }
        for y in g.composer.y..g.composer.bottom() {
            assert_eq!(buffer[(g.composer.x, y)].symbol(), " ");
            if !no_color {
                for x in g.composer.x..g.composer.right() {
                    assert_eq!(buffer[(x, y)].bg, RAISED);
                }
            }
        }
        if no_color {
            neutral(buffer);
        }
    }
}

#[test]
fn full_width_colors_keep_text_wrapping_padding_and_chat_boundaries() {
    let mut editor = Editor::default();
    editor.insert("draft 界e\u{301}");
    let lines = [user("Sent café and 界e\u{301}.", 0, true, true)];
    for no_color in [false, true] {
        for mode in [ShellMode::Home, ShellMode::Active] {
            for width in [13, 48, 80, 120, 186] {
                let area = Rect::new(3, 2, width, 24);
                let mut p = projection(&editor, no_color);
                p.mode = mode;
                p.transcript = &lines;
                let mut terminal = Terminal::new(TestBackend::new(width + 6, 28)).unwrap();
                let completed = terminal
                    .draw(|frame| {
                        draw_canvas(frame, frame.area(), no_color);
                        draw_content(frame, area, &p);
                    })
                    .unwrap();
                let buffer = completed.buffer;
                let g = shell_geometry(area, &p, false);
                assert_eq!(
                    (g.editor.x, g.editor.width),
                    (area.x + 3, width - 4),
                    "the input starts after the › marker and spans the band"
                );
                let mut surface_rows = (g.composer.y..g.composer.bottom())
                    .map(|y| (y, g.composer))
                    .collect::<Vec<_>>();
                if mode == ShellMode::Active {
                    let rows = wrap_source_lines(&lines, g.transcript.width);
                    // Latest content is bottom-aligned in the transcript area.
                    let top = g.transcript.bottom() - rows.len() as u16;
                    surface_rows
                        .extend((top..top + rows.len() as u16).map(|y| (y, g.user_surface)));
                    let inset = if g.transcript.width >= 12 {
                        2
                    } else {
                        u16::from(g.transcript.width >= 2)
                    };
                    assert!(
                        (top..top + rows.len() as u16)
                            .any(|y| buffer[(g.transcript.x + inset, y)].symbol() == "S"),
                        "sent text retains its inset at width {width}"
                    );
                    for y in top..top + rows.len() as u16 {
                        let row = (area.x..area.right())
                            .map(|x| buffer[(x, y)].symbol())
                            .collect::<String>();
                        assert!(!row.contains("Example model") && !row.contains("You"));
                    }
                    assert_eq!(
                        g.transcript.width,
                        width - 2,
                        "background growth must not reflow source"
                    );
                }
                for (y, surface) in surface_rows {
                    assert_eq!(
                        buffer[(surface.x, y)].symbol(),
                        if surface != g.composer && user_left_inset(surface.width) >= 2 {
                            "▌"
                        } else {
                            " "
                        },
                    );
                    assert_eq!(buffer[(surface.right() - 1, y)].symbol(), " ");
                    if !no_color {
                        for x in surface.x..surface.right() {
                            assert_eq!(
                                buffer[(x, y)].bg,
                                RAISED,
                                "fill to both pane edges at {mode:?} {width} ({x}, {y})"
                            );
                        }
                    }
                }
                for y in 0..28 {
                    for x in [area.x - 1, area.right()] {
                        assert_eq!(buffer[(x, y)].symbol(), " ");
                        assert_eq!(
                            buffer[(x, y)].bg,
                            if no_color { Color::Reset } else { GROUND },
                            "never bleed into the border/sidebar/workspace"
                        );
                    }
                }
                if no_color {
                    neutral(buffer);
                }
                assert_eq!(editor.text(), "draft 界e\u{301}");
            }
        }
    }
}

#[test]
fn terminal_status_marks_are_distinct_even_in_one_cell_and_no_color() {
    let editor = Editor::default();
    for (status, indicator, mark) in [
        (Some(RowStatus::Ask), "", '!'),
        (Some(RowStatus::Question), "", '?'),
        (Some(RowStatus::Limited), "", '◷'),
        (Some(RowStatus::Working), "", '◐'),
        (Some(RowStatus::Failed), "", '×'),
        (Some(RowStatus::Done), "", '•'),
        (None, "unconfirmed", '!'),
        (None, "dirty", '•'),
    ] {
        let tabs = [TabProjection {
            id: TabId(1),
            title: "Retained chat",
            selected: true,
            indicator,
        }];
        for no_color in [false, true] {
            let mut p = projection(&editor, no_color);
            p.tabs = &tabs;
            for width in [1, 2, 7, 20, 40] {
                let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
                let completed = terminal
                    .draw(|frame| {
                        draw_tabs(frame, frame.area(), &p, false, |_| {
                            status.map(|status| (status, status.glyph()))
                        })
                    })
                    .unwrap();
                assert!(
                    visible(completed.buffer).contains(mark),
                    "{status:?} {indicator} at width {width}"
                );
                assert!(!visible(completed.buffer).contains('◌'));
                if no_color {
                    neutral(completed.buffer);
                }
            }
        }
    }
}

#[test]
fn narrow_user_surface_has_no_stripe_without_dropping_source_cells() {
    for width in 1..12 {
        let lines = [user("abc", 0, true, true)];
        let area = Rect::new(2, 1, width, 8);
        let rows = wrap_source_lines(&lines, area.width);
        let content = rows
            .iter()
            .filter(|row| !row.padding)
            .flat_map(|row| row.line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert_eq!(content, "abc");
        let mut terminal = Terminal::new(TestBackend::new(16, 10)).unwrap();
        terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), false);
                draw_rows(frame, area, area, rows.into_iter(), Rect::default(), false);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = visible(buffer);
        assert!(!text.contains(['▎', '▌']));
        if width > 1 {
            assert_eq!(buffer[(area.x, area.y)].symbol(), " ");
        }
        assert_eq!(
            buffer[(area.x + u16::from(width > 1), area.y)].symbol(),
            "a"
        );
        for y in 0..10 {
            assert_eq!(buffer[(1, y)].bg, GROUND);
            assert_eq!(buffer[(area.right(), y)].bg, GROUND);
        }
    }
}

#[test]
fn literal_stripes_remain_user_source_not_surface_decoration() {
    let text = "▎ Keep this literal character. 界";
    let lines = [user(text, 0, true, true)];
    for no_color in [false, true] {
        let area = Rect::new(2, 1, 44, 3);
        let rows = wrap_source_lines(&lines, area.width);
        let content = rows
            .iter()
            .filter(|row| !row.padding)
            .flat_map(|row| row.line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert_eq!(content, text);
        let mut terminal = Terminal::new(TestBackend::new(48, 5)).unwrap();
        let completed = terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), no_color);
                draw_rows(
                    frame,
                    area,
                    area,
                    rows.into_iter(),
                    Rect::default(),
                    no_color,
                );
            })
            .unwrap();
        let buffer = completed.buffer;
        assert_eq!(
            visible(buffer).matches('▎').count(),
            1,
            "only the actual source glyph"
        );
        assert_eq!(
            visible(buffer).matches('▌').count(),
            1,
            "no blank accent rows"
        );
        assert_eq!(buffer[(area.x, area.y)].symbol(), "▌");
        assert_eq!(buffer[(area.x + 2, area.y)].symbol(), "▎");
        if no_color {
            neutral(buffer);
        }
    }
}

#[test]
fn user_header_anchors_text_not_decoration_through_reflow_and_growth() {
    let text = "界 café e\u{301} 👩‍💻 ".repeat(20);
    let source = user(&text, 0, false, true);
    let header = SourceLine {
        anchor: source.anchor,
        line: Line::raw("You"),
        layout: SourceLayout::UserHeader {
            trailing: Line::default(),
        },
    };
    let rows = wrap_source_lines(&[header.clone(), source.clone()], 17);
    assert_eq!(rows.iter().filter(|row| row.padding).count(), 1);
    assert!(rows[0].padding, "only the author header");
    let (_, reading) = transcript_viewport(&rows, 4, ReadingPosition::FollowLatest, -1000);
    assert_eq!(
        reading,
        ReadingPosition::Anchored {
            source: source.anchor,
            viewport_row: 1
        }
    );
    let joined = rows
        .iter()
        .filter(|row| !row.padding)
        .flat_map(|row| row.line.spans.iter().map(|span| span.content.as_ref()))
        .collect::<String>();
    assert_eq!(joined, text);
    for width in [7, 17, 31, 80] {
        let grown = [
            header.clone(),
            user(&text, 0, false, false),
            user("new retained tail", 1, false, true),
        ];
        let rows = wrap_source_lines(&grown, width);
        let (start, retained) = transcript_viewport(&rows, 4, reading, 0);
        assert_eq!(retained, reading);
        assert!(rows[start].padding && !rows[start + 1].padding);
        assert_eq!(rows[start + 1].source, source.anchor);
        for row in rows.iter().filter(|row| row.source.line == 0) {
            assert!(text.is_char_boundary(row.source.byte));
        }
        let middle = rows
            .iter()
            .find(|row| !row.padding && row.source.byte > 0)
            .unwrap()
            .source;
        let (at, _) = transcript_viewport(
            &rows,
            1,
            ReadingPosition::Anchored {
                source: middle,
                viewport_row: 0,
            },
            0,
        );
        assert!(!rows[at].padding);
        assert_eq!(rows[at].source, middle);
    }
}

#[test]
fn compact_composer_preserves_draft_viewport_focus_and_notice_above_the_band() {
    let mut editor = Editor::default();
    editor.insert("first\nsecond\nthird 界\nretained tail");
    let source = editor.text().to_owned();
    for no_color in [false, true] {
        let mut p = projection(&editor, no_color);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let g = shell_geometry(Rect::new(0, 0, 80, 24), &p, false);
        terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), no_color);
                draw_composer(frame, g, &p);
            })
            .unwrap();
        let cursor = terminal.get_cursor_position().unwrap();
        assert!(cursor.x >= g.editor.x && cursor.x < g.editor.right());
        assert!(cursor.y >= g.editor.y && cursor.y < g.editor.bottom());
        let buffer = terminal.backend().buffer();
        assert_eq!(g.composer.height, 6);
        assert!(visible(buffer).contains("first") && visible(buffer).contains("third 界"));
        assert!(visible(buffer).contains("retained tail"));
        assert_eq!(buffer[(g.composer.x, g.composer.y)].symbol(), " ");
        assert!(!visible(buffer).contains('▎'));
        if no_color {
            neutral(buffer);
        }
        p.focus = FocusTarget::Transcript;
        p.status = "Save unknown; edits retained";
        let g = shell_geometry(Rect::new(0, 0, 80, 24), &p, false);
        terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), no_color);
                draw_composer(frame, g, &p);
                draw_notice(frame, g.notice, &p);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(g.composer.x, g.composer.y)].symbol(), " ");
        assert!(!visible(buffer).contains('▎'));
        assert!(visible(buffer).contains("Save unknown; edits retained"));
        assert!(!visible(buffer).contains("ctrl+p"));
        assert_eq!(editor.text(), source);
    }
}

#[test]
fn all_small_shell_surfaces_stay_inside_their_supplied_area() {
    let mut editor = Editor::default();
    editor.insert("界e\u{301}👩‍💻");
    let lines = [user("界e\u{301}👩‍💻", 0, true, true)];
    let mut terminal = Terminal::new(TestBackend::new(30, 25)).unwrap();
    for width in 1..=24 {
        for height in 1..=20 {
            for mode in [ShellMode::Home, ShellMode::Active] {
                let mut p = projection(&editor, true);
                p.mode = mode;
                p.transcript = &lines;
                let area = Rect::new(2, 2, width, height);
                let g = ShellGeometry::with_notice_rows(area, mode, false, 0);
                for rect in [
                    g.branding,
                    g.transcript,
                    g.user_surface,
                    g.composer,
                    g.editor,
                    g.toolbar,
                    g.notice,
                    g.prompt,
                    g.overlay,
                ] {
                    assert!(rect.x >= area.x && rect.y >= area.y);
                    assert!(
                        rect.right() <= area.right() && rect.bottom() <= area.bottom(),
                        "{rect:?} outside {area:?}"
                    );
                }
                // Assert the entire production frame across successive geometries.
                // TestBackend retains skipped cells underneath wide graphemes; its
                // old hidden symbols are not a physical-terminal overpaint oracle.
                let completed = terminal
                    .draw(|frame| {
                        draw_content(frame, area, &p);
                    })
                    .unwrap();
                let buffer = completed.buffer;
                neutral(buffer);
                assert!(
                    !visible(buffer).contains('▎'),
                    "no decorative stripe at {mode:?} {area:?}"
                );
                for y in 0..25 {
                    for x in 0..30 {
                        if x < area.x || x >= area.right() || y < area.y || y >= area.bottom() {
                            assert_eq!(
                                buffer[(x, y)].symbol(),
                                " ",
                                "frame paint escaped {mode:?} {area:?} at ({x}, {y})"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn split_context_right_source_resolves_after_narrow_reflow() {
    let before = DiffCell {
        anchor: SourceAnchor {
            block: 2,
            line: 100,
            byte: 0,
        },
        number: 4,
        changed: false,
        line: Line::from("unchanged café 界".repeat(8)),
    };
    let after = DiffCell {
        anchor: SourceAnchor {
            block: 2,
            line: 200,
            byte: 0,
        },
        number: 9,
        ..before.clone()
    };
    let source = SourceLine {
        anchor: SourceAnchor {
            block: 2,
            line: 0,
            byte: 0,
        },
        line: Line::default(),
        layout: SourceLayout::DiffBlock {
            before: vec![before],
            after: vec![after],
            digits: 1,
        },
    };
    let wide = wrap_source_lines(std::slice::from_ref(&source), 100);
    let target = wide
        .iter()
        .flat_map(|row| &row.aliases)
        .find(|anchor| anchor.byte > 0)
        .copied()
        .unwrap();
    for width in [1, 7, 40, 100] {
        let rows = wrap_source_lines(std::slice::from_ref(&source), width);
        let (at, _) = transcript_viewport(
            &rows,
            1,
            ReadingPosition::Anchored {
                source: target,
                viewport_row: 0,
            },
            0,
        );
        assert!(!rows[at].padding);
        assert!(rows[at]
            .aliases
            .iter()
            .any(|anchor| anchor.line == target.line && anchor.byte <= target.byte));
        assert!(rows.iter().all(|row| row.line.width() <= width as usize));
    }
}
