//! Borrowed terminal presentation/input contracts; renderers never start effects.
use super::editor::Editor;
use super::events::TabId;
use ratatui::layout::Rect;
use ratatui::text::Line;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellMode {
    Home,
    Active,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    Composer,
    Transcript,
    Overlay,
    Workbench,
    Sidebar,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerKind {
    Commands,
    Chats,
    Projects,
    Models,
    Agents,
    Effort,
    Access,
    Attachments,
    Machines,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkbenchSection {
    NewTool,
    Terminal,
    Editor,
    Subagents,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UiIntent {
    OpenPicker(PickerKind),
    CloseSurface,
    Send,
    Stop,
    NewDraft,
    ActivateTab(TabId),
    CloseTab(TabId),
    ReopenTab,
    OpenChat(i64),
    OpenWorkbench(WorkbenchSection),
    CloseWorkbench,
    InspectTool(String),
    SaveBuffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceAnchor {
    pub block: u64,
    pub line: usize,
    /// UTF-8 boundary in the source line, never a terminal cell coordinate.
    pub byte: usize,
}
/// One numbered side of a captured diff, with its own retained source anchor.
/// The view pairs these cells; it never parses a rendered diff to recover them.
#[derive(Clone, Debug)]
pub(crate) struct DiffCell {
    pub anchor: SourceAnchor,
    pub number: usize,
    pub changed: bool,
    pub line: Line<'static>,
}
#[derive(Clone, Debug, Default)]
pub(crate) enum SourceLayout {
    #[default]
    Plain,
    /// User-message surface boundaries; padding is visual, never source text.
    UserText {
        first: bool,
        last: bool,
    },
    UserHeader {
        trailing: Line<'static>,
    },
    CardTop {
        trailing: Line<'static>,
        tone: CardTone,
    },
    CardBottom,
    ToolHeader {
        trailing: Line<'static>,
        gap: usize,
        inset: bool,
    },
    CodeHeader,
    CodeRow {
        number: usize,
        digits: usize,
    },
    ToolBody {
        gutter: String,
    },
    DiffBlock {
        before: Vec<DiffCell>,
        after: Vec<DiffCell>,
        digits: usize,
    },
    CodeBottom,
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum CardTone {
    Tools,
    Failure,
    Code,
}
#[derive(Clone, Debug)]
pub(crate) struct SourceLine {
    pub anchor: SourceAnchor,
    pub line: Line<'static>,
    pub layout: SourceLayout,
}
impl SourceLine {
    pub(crate) fn searchable_text(&self) -> String {
        let mut text: String = self.line.spans.iter().map(|s| s.content.as_ref()).collect();
        if let SourceLayout::ToolHeader { trailing, .. } | SourceLayout::CardTop { trailing, .. } =
            &self.layout
        {
            text.push(' ');
            text.extend(trailing.spans.iter().map(|s| s.content.as_ref()));
        }
        text
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadingPosition {
    FollowLatest,
    Anchored {
        source: SourceAnchor,
        viewport_row: u16,
    },
}

pub(crate) struct TabProjection<'a> {
    pub id: TabId,
    pub title: &'a str,
    pub selected: bool,
    pub indicator: &'a str,
}
pub(crate) struct OverlayRow<'a> {
    pub label: &'a str,
    pub detail: &'a str,
    pub available: bool,
    pub group: &'a str,
    pub trailing: &'a str,
}
pub(crate) struct OverlayProjection<'a> {
    pub title: &'a str,
    pub query: &'a str,
    pub placeholder: &'a str,
    pub count: Option<(usize, usize)>,
    pub empty: Option<&'a str>,
    pub action_error: Option<&'a str>,
    pub searchable: bool,
    pub rows: &'a [OverlayRow<'a>],
    pub selected: usize,
    pub hints: &'a [(&'a str, u8)],
    /// A separate action below searchable rows, with its own selection.
    pub footer: Option<(&'a str, bool)>,
}
pub(crate) struct ShellProjection<'a> {
    pub mode: ShellMode,
    pub focus: FocusTarget,
    pub no_color: bool,
    pub tabs: &'a [TabProjection<'a>],
    pub editor: &'a Editor,
    pub question: Option<super::transcript::questions::Band<'a>>,
    pub transcript: &'a [SourceLine],
    pub reading: ReadingPosition,
    /// Relative visual rows requested since the last draw (negative = older).
    pub scroll_rows: isize,
    pub status: &'a str,
    pub agent: Option<&'a str>,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub title: &'a str,
    pub project: &'a str,
    pub usage: Option<(u64, u64)>,
    pub status_mode: &'a str,
    pub running_count: usize,
    pub access: &'a str,
    /// The machine this terminal is on; empty when only this computer is used.
    pub machine: &'a str,
    pub attachments: usize,
    /// Animated "working" line while a run is active; empty when idle.
    pub activity: &'a str,
    /// Blocks that just arrived: (block id, still bright). Empty when idle.
    pub fresh: &'a [(u64, bool)],
    pub overlay: Option<&'a OverlayProjection<'a>>,
    /// The todo list, drawn at the bottom of the transcript area in the rows it is given.
    pub pinned: &'a [kanto_contracts::todos::Todo],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShellGeometry {
    pub tabs: Rect,
    pub branding: Rect,
    pub chat_frame: Rect,
    pub transcript: Rect,
    /// Full chat width for user-message color only; wrapping stays in transcript.
    pub user_surface: Rect,
    /// A single notice line, empty when there is nothing to say.
    pub notice: Rect,
    /// The input band, above the controls and keyboard hints.
    pub composer: Rect,
    /// The `›` marker on the first input row.
    pub prompt: Rect,
    pub editor: Rect,
    /// Agent and model on the left, access on the right.
    pub toolbar: Rect,
    pub hints: Rect,
    pub overlay: Rect,
}

impl ShellGeometry {
    pub(crate) fn calculate(area: Rect, mode: ShellMode) -> Self {
        Self::layout(area, mode, true, 0, 1)
    }
    /// `notice_rows` reserves the notice line and, for action failures, a gap.
    #[cfg(test)]
    pub(crate) fn with_notice_rows(
        area: Rect,
        mode: ShellMode,
        with_tabs: bool,
        notice_rows: u16,
    ) -> Self {
        Self::layout(area, mode, with_tabs, notice_rows, 1)
    }
    pub(crate) fn layout(
        area: Rect,
        mode: ShellMode,
        with_tabs: bool,
        notice_rows: u16,
        draft_rows: u16,
    ) -> Self {
        if area.is_empty() {
            return Self::default();
        }
        let tab_height = u16::from(with_tabs && area.height >= 4);
        let tabs = Rect::new(area.x, area.y, area.width, tab_height);
        let top = tabs.bottom();
        let remaining = area.height - tab_height;
        let hint_rows = u16::from(area.width >= 54 && remaining >= 10);
        let control_rows = u16::from(remaining >= 4);
        let padding = u16::from(remaining >= 3);
        let editor_height = draft_rows.min(
            (remaining - hint_rows - control_rows - padding * 2)
                .saturating_sub(if remaining >= 9 { 3 + notice_rows } else { 0 })
                .max(1),
        );
        let composer_height = editor_height + padding * 2;
        let composer_y = area.bottom() - hint_rows - control_rows - composer_height;
        let composer = Rect::new(area.x, composer_y, area.width, composer_height);
        let marker = u16::from(area.width >= 5);
        let editor = Rect::new(
            area.x + marker * 3,
            composer_y + padding,
            area.width - marker * 4,
            editor_height,
        );
        let prompt = Rect::new(area.x + marker, editor.y, marker, marker);
        let inset = u16::from(area.width >= 3);
        let toolbar = Rect::new(
            area.x + inset,
            composer.bottom(),
            area.width - 2 * inset,
            control_rows,
        );
        let hints = Rect::new(toolbar.x, toolbar.bottom(), toolbar.width, hint_rows);
        let notice_space = notice_rows.min(composer_y - top);
        let notice = Rect::new(
            toolbar.x,
            composer_y - notice_space,
            toolbar.width,
            notice_space.min(1),
        );
        let space = notice.y - top;
        let chat_frame = Rect::new(area.x, top, area.width, space);
        let framed = mode == ShellMode::Active && space >= 3 && area.width >= 3;
        let border = u16::from(framed);
        let transcript = Rect::new(
            area.x + border,
            top + border,
            area.width - 2 * border,
            if mode == ShellMode::Active {
                space - 2 * border
            } else {
                0
            },
        );
        let user_surface = transcript;
        let branding_height = if mode == ShellMode::Home && space >= 3 {
            3
        } else {
            0
        };
        let branding = Rect::new(
            area.x,
            top + (space - branding_height) / 2,
            area.width,
            branding_height,
        );
        let overlay_width = area
            .width
            .saturating_sub(if area.width >= 8 { 4 } else { 0 })
            .min(60);
        let overlay_height = area
            .height
            .saturating_sub(if area.height >= 8 { 6 } else { 0 })
            .min(26);
        let overlay = Rect::new(
            area.x + (area.width - overlay_width) / 2,
            area.y + (area.height - overlay_height) / 2,
            overlay_width,
            overlay_height,
        );
        Self {
            tabs,
            branding,
            chat_frame,
            transcript,
            user_surface,
            notice,
            composer,
            prompt,
            editor,
            toolbar,
            hints,
            overlay,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct QuestionViewport {
    pub scroll: usize,
    pub page_rows: usize,
    pub max_scroll: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct RenderFeedback {
    pub overlay_rows: usize,
    pub question_view: Option<QuestionViewport>,
    pub agent_numbers: usize,
    pub geometry: ShellGeometry,
    pub editor_width: u16,
    pub reading: ReadingPosition,
    /// The block painted on each transcript row, top row first; `None` for padding.
    pub blocks: Vec<Option<SourceAnchor>>,
    pub copy_hits: Vec<(Rect, SourceAnchor)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn band_is_pinned_to_the_bottom_and_the_notice_sits_right_above_it() {
        for mode in [ShellMode::Home, ShellMode::Active] {
            for notice in [false, true] {
                let area = Rect::new(3, 2, 80, 24);
                let g = ShellGeometry::with_notice_rows(area, mode, false, u16::from(notice));
                assert_eq!(g.hints.bottom(), area.bottom());
                assert_eq!(g.composer.bottom(), g.toolbar.y);
                assert_eq!(g.composer.height, 3);
                assert_eq!(g.editor.height, 1);
                assert_eq!(g.editor.y - g.composer.y, 1);
                assert_eq!(g.composer.bottom() - g.editor.bottom(), 1);
                assert_eq!((g.prompt.x, g.prompt.width), (g.editor.x - 2, 1));
                assert_eq!(g.prompt.y, g.editor.y);
                assert_eq!(g.notice.height, u16::from(notice));
                assert_eq!(g.notice.bottom(), g.composer.y);
                if mode == ShellMode::Active {
                    assert!(g.transcript.bottom() <= g.notice.y);
                }
            }
        }
    }
    #[test]
    fn every_surface_clamps_and_the_input_spans_the_band() {
        for (w, h) in [
            (186, 46),
            (120, 36),
            (80, 24),
            (13, 7),
            (3, 2),
            (1, 1),
            (0, 0),
        ] {
            for mode in [ShellMode::Home, ShellMode::Active] {
                let area = Rect::new(2, 3, w, h);
                let g = ShellGeometry::calculate(area, mode);
                if w == 0 || h == 0 {
                    continue;
                }
                for rect in [
                    g.tabs,
                    g.branding,
                    g.chat_frame,
                    g.hints,
                    g.transcript,
                    g.user_surface,
                    g.notice,
                    g.composer,
                    g.prompt,
                    g.editor,
                    g.toolbar,
                    g.overlay,
                ] {
                    assert!(rect.x >= area.x && rect.y >= area.y, "{rect:?}");
                    assert!(
                        rect.right() <= area.right() && rect.bottom() <= area.bottom(),
                        "{rect:?} outside {area:?}"
                    );
                }
                assert!(g.editor.height >= 1);
                assert!(g.editor.width <= g.composer.width);
                assert_eq!((g.composer.x, g.composer.width), (area.x, area.width));
                assert_eq!(
                    (g.user_surface.x, g.user_surface.width),
                    (g.transcript.x, g.transcript.width)
                );
                if w >= 80 {
                    assert_eq!(
                        (g.editor.x, g.editor.right()),
                        (area.x + 3, area.right() - 1),
                        "the input spans the band in a new chat and in a chat"
                    );
                }
                if mode == ShellMode::Home && g.branding.height > 0 {
                    assert!(
                        (g.branding.y - g.tabs.bottom())
                            .abs_diff(g.composer.y - g.branding.bottom())
                            <= 1,
                        "the logo is centered above the band: {g:?}"
                    );
                }
            }
        }
    }
}
