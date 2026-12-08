//! Shared roles from the Crisp terminal palette.
use ratatui::style::{Color, Modifier, Style};

pub(crate) const GROUND: Color = Color::Rgb(0x11, 0x11, 0x11);
pub(crate) const BG: Color = Color::Rgb(0x18, 0x18, 0x18);
pub(crate) const SIDEBAR: Color = Color::Rgb(0x14, 0x14, 0x14);
pub(crate) const TAB_STRIP: Color = Color::Rgb(0x0d, 0x0d, 0x0d);
pub(crate) const TAB_ACTIVE: Color = Color::Rgb(0x23, 0x23, 0x23);
pub(crate) const PANEL: Color = Color::Rgb(0x1d, 0x1d, 0x1d);
pub(crate) const RAISED: Color = Color::Rgb(0x29, 0x29, 0x29);
pub(crate) const INPUT: Color = Color::Rgb(0x1d, 0x1d, 0x1d);
pub(crate) const SELECTED: Color = Color::Rgb(0x30, 0x30, 0x30);
pub(crate) const LINE: Color = Color::Rgb(0x38, 0x38, 0x38);
pub(crate) const TEXT: Color = Color::Rgb(0xf8, 0xf8, 0xf8);
pub(crate) const SECONDARY: Color = Color::Rgb(0xb4, 0xb4, 0xb4);
pub(crate) const MUTED: Color = Color::Rgb(0x98, 0x98, 0x98);
pub(crate) const ACCENT: Color = Color::Rgb(0x2f, 0x80, 0xed);
pub(crate) const LINK: Color = Color::Rgb(0x70, 0xa7, 0xf7);
pub(crate) const GREEN: Color = Color::Rgb(0x78, 0xc9, 0x95);
pub(crate) const RED: Color = Color::Rgb(0xff, 0x9d, 0xa6);
pub(crate) const ORANGE: Color = Color::Rgb(0xe6, 0xbd, 0x79);
pub(crate) const PURPLE: Color = Color::Rgb(0xc4, 0xa7, 0xd5);
pub(crate) const GREEN_BG: Color = Color::Rgb(0x17, 0x3b, 0x27);
pub(crate) const RED_BG: Color = Color::Rgb(0x4a, 0x21, 0x1f);
pub(crate) const SYNTAX_KEYWORD: Color = Color::Rgb(0xff, 0x7b, 0x72);
pub(crate) const SYNTAX_FUNCTION: Color = Color::Rgb(0xd2, 0xa8, 0xff);
pub(crate) const SYNTAX_STRING: Color = Color::Rgb(0xa5, 0xd6, 0xff);
pub(crate) const SYNTAX_NUMBER: Color = Color::Rgb(0x79, 0xc0, 0xff);
pub(crate) const SYNTAX_TYPE: Color = Color::Rgb(0xff, 0xa6, 0x57);
pub(crate) const SYNTAX_COMMENT: Color = Color::Rgb(0x6e, 0x76, 0x81);

pub(super) fn task_line(task: &str) -> &str {
    task.trim().lines().next().unwrap_or_default().trim()
}

pub(super) fn action_notice_color(message: &str, otherwise: Color) -> Color {
    if message.starts_with("Couldn't ") {
        RED
    } else {
        otherwise
    }
}

pub(crate) fn color(no_color: bool, value: Color) -> Color {
    if no_color {
        Color::Reset
    } else {
        value
    }
}

pub(crate) fn style(no_color: bool, foreground: Color, background: Color) -> Style {
    Style::default()
        .fg(color(no_color, foreground))
        .bg(color(no_color, background))
}

pub(crate) fn selected(no_color: bool) -> Style {
    if no_color {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        style(false, TEXT, SELECTED).add_modifier(Modifier::BOLD)
    }
}
