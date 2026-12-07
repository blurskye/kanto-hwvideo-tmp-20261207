use kanto_contracts::projects::terminal::*;

/// Clipboard/title/window commands deliberately have no host-side effects.
/// Only bounded standard terminal query replies enter the PTY input queue.
#[derive(Default)]
pub(super) struct Queries {
    pub replies: Vec<u8>,
    pub overflow: bool,
}
impl vt100::Callbacks for Queries {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let arg = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let reply = match (i1, i2, c, arg) {
            (None, None, 'n', 5) => "\x1b[0n".to_owned(),
            (None, None, 'n', 6) => {
                let (r, c) = screen.cursor_position();
                format!(
                    "\x1b[{};{}R",
                    r + 1,
                    c.min(screen.size().1.saturating_sub(1)) + 1
                )
            }
            (None, None, 'c', 0) => "\x1b[?1;2c".to_owned(),
            _ => return,
        };
        if self.replies.len() + reply.len() <= 4096 {
            self.replies.extend_from_slice(reply.as_bytes());
        } else {
            self.overflow = true;
        }
    }
}
pub(super) type Parser = vt100::Parser<Queries>;
// History retains its original row sizes. Allow for vector capacity above
// length when a row or the history grows.
pub(super) const HISTORY_BYTES: usize =
    SCROLLBACK_ROWS * MAX_COLS as usize * std::mem::size_of::<vt100::Cell>() * 2;
pub(super) fn parser(size: TerminalSize) -> Parser {
    Parser::new_with_callbacks(size.rows, size.cols, SCROLLBACK_ROWS, Queries::default())
}
fn color(value: vt100::Color) -> TerminalColor {
    match value {
        vt100::Color::Default => TerminalColor::Default,
        vt100::Color::Idx(index) => TerminalColor::Indexed { index },
        vt100::Color::Rgb(r, g, b) => TerminalColor::Rgb { r, g, b },
    }
}
/// Scrollback rows keep the width they had before a resize, so a wider view can
/// ask for cells those rows do not have. Missing columns are blank, not a panic.
fn cell_view(cell: Option<&vt100::Cell>) -> TerminalCell {
    let Some(cell) = cell else {
        return TerminalCell {
            text: String::new(),
            wide: false,
            continuation: false,
            foreground: TerminalColor::Default,
            background: TerminalColor::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false,
        };
    };
    TerminalCell {
        text: cell.contents().to_owned(),
        wide: cell.is_wide(),
        continuation: cell.is_wide_continuation(),
        foreground: color(cell.fgcolor()),
        background: color(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        inverse: cell.inverse(),
    }
}
pub(super) fn project(parser: &mut Parser, scrollback: usize) -> TerminalScreen {
    // The session lock excludes parsing and other readers until the offset is restored.
    let screen = parser.screen_mut();
    let original = screen.scrollback();
    screen.set_scrollback(SCROLLBACK_ROWS);
    let available = screen.scrollback();
    screen.set_scrollback(scrollback.min(SCROLLBACK_ROWS));
    let (rows, cols) = screen.size();
    let (cursor_row, cursor_col) = screen.cursor_position();
    let view = TerminalScreen {
        size: TerminalSize { rows, cols },
        rows: (0..rows)
            .map(|r| TerminalRow {
                wrapped: screen.row_wrapped(r),
                cells: (0..cols).map(|c| cell_view(screen.cell(r, c))).collect(),
            })
            .collect(),
        cursor_row,
        cursor_col: cursor_col.min(cols - 1),
        cursor_visible: !screen.hide_cursor() && screen.scrollback() == 0,
        scrollback: screen.scrollback(),
        scrollback_available: available,
        modes: TerminalModes {
            application_cursor: screen.application_cursor(),
            application_keypad: screen.application_keypad(),
            bracketed_paste: screen.bracketed_paste(),
            alternate_screen: screen.alternate_screen(),
            mouse_reporting: screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None,
        },
    };
    screen.set_scrollback(original);
    view
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_ansi_cursor_modes_and_history_are_projected_not_interpreted_as_html() {
        let mut parser = parser(TerminalSize { rows: 3, cols: 12 });
        parser.process("\x1b[31m界e\u{301}<tag>\x1b[0m\x1b[?2004h\x1b[?1h".as_bytes());
        let view = project(&mut parser, 0);
        assert_eq!(view.rows[0].cells[0].text, "界");
        assert!(view.rows[0].cells[0].wide);
        assert!(view.rows[0].cells[1].continuation);
        assert_eq!(view.rows[0].cells[2].text, "e\u{301}");
        assert_eq!(
            view.rows[0].cells[0].foreground,
            TerminalColor::Indexed { index: 1 }
        );
        assert!(view.modes.application_cursor && view.modes.bracketed_paste);
        parser.process(b"\r\n1\r\n2\r\n3\r\n4");
        assert!(project(&mut parser, 1).scrollback > 0);
        assert_eq!(parser.screen().scrollback(), 0);
        parser.screen_mut().set_size(4, 20);
        assert_eq!(
            project(&mut parser, 0).size,
            TerminalSize { rows: 4, cols: 20 }
        );
    }
    #[test]
    fn cursor_query_clamps_pending_wrap_for_narrow_and_wide_characters() {
        for text in ["AB", "界"] {
            let mut parser = parser(TerminalSize { rows: 2, cols: 2 });
            parser.process(format!("{text}\x1b[6n").as_bytes());
            assert_eq!(parser.callbacks().replies, b"\x1b[1;2R");
            assert_eq!(project(&mut parser, 0).cursor_col, 1);
        }
    }
    #[test]
    fn osc_clipboard_is_inert_and_query_replies_are_bounded() {
        let mut parser = parser(TerminalSize::default());
        parser.process(b"\x1b]52;c;c2VjcmV0\x07\x1b[6n");
        assert_eq!(parser.callbacks().replies, b"\x1b[1;1R");
        for _ in 0..2000 {
            parser.process(b"\x1b[6n");
        }
        assert!(parser.callbacks().replies.len() <= 4096);
        assert!(parser.callbacks().overflow);
    }
    #[test]
    fn scrollback_is_bounded_and_alternate_screen_does_not_replace_primary() {
        let mut parser = parser(TerminalSize { rows: 2, cols: 8 });
        for _ in 0..3000 {
            parser.process(b"line\r\n");
        }
        assert_eq!(
            project(&mut parser, SCROLLBACK_ROWS).scrollback_available,
            SCROLLBACK_ROWS
        );
        parser.process(b"\x1b[?1049hother");
        assert!(project(&mut parser, 0).modes.alternate_screen);
        parser.process(b"\x1b[?1049l");
        assert!(!project(&mut parser, 0).modes.alternate_screen);
    }
    #[test]
    fn widening_then_scrolling_history_projects_blank_missing_columns() {
        let mut parser = parser(TerminalSize { rows: 2, cols: 4 });
        // "abcd" scrolls into history at width 4; the live rows are then widened.
        parser.process(b"abcd\r\nefgh\r\nijkl");
        parser.screen_mut().set_size(2, 8);
        let view = project(&mut parser, 1);
        assert_eq!(view.rows[0].cells[0].text, "a");
        assert_eq!(view.rows[0].cells[7].text, "");
        assert_eq!(view.rows[0].cells[7].foreground, TerminalColor::Default);
    }
}
