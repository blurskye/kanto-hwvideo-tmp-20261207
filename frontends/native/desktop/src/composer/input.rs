//! Text input with IME, selection, clipboard and soft wrapping. One element
//! paints every paragraph; paragraphs are shaped once per layout pass.

use super::mentions;
use crate::settings::prefs;
use crate::theme::{px, Theme, RADIUS, ROW};
use gpui::Font;
use gpui::{
    actions, div, fill, hsla, point, prelude::*, relative, size, App, AvailableSpace, Bounds,
    ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ScrollWheelEvent, SharedString, Size,
    Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use kanto_contracts::{
    conversations::drafts::MAX_COMPOSER_DRAFT_BYTES, device_preferences::SendShortcut,
};
use kanto_frontend_shared::conversations::chips::{self, Chip, ChipKind, DeleteDirection};
use std::cell::RefCell;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    kanto_input,
    [
        DeleteBack,
        DeleteForward,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveLineStart,
        MoveLineEnd,
        SelectAllText,
        CopySelection,
        CutSelection,
        PasteClipboard,
        Submit,
        SubmitWithControl,
        InsertNewline,
    ]
);

/// Key bindings for every text input. Bound once at startup in `main`.
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some("TextInput");
    vec![
        KeyBinding::new("backspace", DeleteBack, context),
        KeyBinding::new("delete", DeleteForward, context),
        KeyBinding::new("left", MoveLeft, context),
        KeyBinding::new("right", MoveRight, context),
        KeyBinding::new("up", MoveUp, context),
        KeyBinding::new("down", MoveDown, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("home", MoveLineStart, context),
        KeyBinding::new("end", MoveLineEnd, context),
        KeyBinding::new("ctrl-a", SelectAllText, context),
        KeyBinding::new("ctrl-c", CopySelection, context),
        KeyBinding::new("ctrl-x", CutSelection, context),
        KeyBinding::new("ctrl-v", PasteClipboard, context),
        KeyBinding::new("enter", Submit, context),
        KeyBinding::new("shift-enter", InsertNewline, context),
        KeyBinding::new("ctrl-enter", SubmitWithControl, context),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// The text changed because of typing, paste, cut or deletion.
    Changed,
    /// The send key was pressed: Enter in a single-line field, or the chat composer's send key.
    Submit,
    /// Up or Down in a single-line field, which keeps the caret where it is so its
    /// owner, such as a list's search, can move its highlight instead.
    Up,
    Down,
}

impl super::Composer {
    pub(crate) fn insert_selection(
        &mut self,
        kind: ChipKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opening_note = matches!(&kind, ChipKind::Quote { .. });
        let token = self.input.update(cx, |input, cx| {
            let range = input.insertion_range();
            input.insert_draft_chip(kind, range, cx)
        });
        let Some(token) = token else {
            return;
        };
        self.quote_note = None;
        if opening_note && self.question_focus.is_none() {
            let field = cx.new(|cx| TextInput::new(cx, "Add a note", false, false));
            let chip_token = token.clone();
            cx.subscribe_in(&field, window, move |this, field, event, window, cx| {
                if !this
                    .quote_note
                    .as_ref()
                    .is_some_and(|(_, current)| current == field)
                {
                    return;
                }
                match event {
                    InputEvent::Changed => {
                        let value = field.read(cx).text().to_owned();
                        let previous = this.input.update(cx, |input, cx| {
                            let mut next = input.chips.clone();
                            let chip = next.iter_mut().find(|chip| chip.token() == chip_token)?;
                            let ChipKind::Quote { note, .. } = &mut chip.kind else {
                                return None;
                            };
                            if value.len() > MAX_COMPOSER_DRAFT_BYTES {
                                return Some(note.clone());
                            }
                            let previous = std::mem::replace(note, value);
                            if !draft_fits(&input.content, &next) {
                                return Some(previous);
                            }
                            input.chips = next;
                            cx.emit(InputEvent::Changed);
                            None
                        });
                        if let Some(previous) = previous {
                            field.update(cx, |field, cx| field.set_text(&previous, cx));
                            crate::toast::show(DRAFT_TOO_LARGE, cx);
                        }
                    }
                    InputEvent::Submit => {
                        this.quote_note = None;
                        this.focus(window, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            self.quote_note = Some((token, field));
            self.focus_input = true;
        } else {
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn quote_details(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (token, field) = self.quote_note.as_ref()?;
        let input = self.input.read(cx);
        let chip = input.chips.iter().find(|chip| chip.token() == token)?;
        let ChipKind::Quote { text, .. } = &chip.kind else {
            return None;
        };
        let button = div()
            .id("remove-quote")
            .h(px(22.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(theme.secondary)
            .hover(|s| s.bg(theme.hover).text_color(theme.text))
            .active(|s| s.bg(theme.hover).text_color(theme.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some((token, _)) = this.quote_note.take() {
                    this.input.update(cx, |input, cx| {
                        if let Some(at) = input.content.find(&token) {
                            input.content.replace_range(at..at + token.len(), "");
                            input.finish_edit(at, cx);
                        }
                    });
                    this.focus(window, cx);
                    cx.notify();
                }
            }))
            .child("Remove");
        Some(
            div()
                .id("quote-peek")
                .mx(px(16.))
                .mb(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(12.))
                .line_height(px(18.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.quote_note = None;
                    cx.notify();
                }))
                .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape"
                        && event.keystroke.modifiers == gpui::Modifiers::default()
                    {
                        this.quote_note = None;
                        this.focus(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("quote-peek-text")
                                .flex_1()
                                .min_w_0()
                                .overflow_y_scroll()
                                .max_h(px(64.))
                                .pl(px(10.))
                                .text_color(theme.secondary)
                                .child(text.clone()),
                        )
                        .child(button),
                )
                .child(
                    div()
                        .px(px(10.))
                        .h(px(ROW))
                        .rounded(px(RADIUS))
                        .border_1()
                        .border_color(theme.line_strong)
                        .bg(theme.input)
                        .font_family(theme.sans)
                        .text_color(theme.text)
                        .flex()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(field.clone())),
                )
                .into_any_element(),
        )
    }
}

const MASK: char = '•';

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteText {
    content: String,
    selection: Range<usize>,
    text: Option<String>,
}

impl PasteText {
    pub(crate) fn has_text(&self) -> bool {
        self.text.as_ref().is_some_and(|text| !text.is_empty())
    }
}

type FilePaste = Box<dyn Fn(PasteText, &mut Context<TextInput>)>;

pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    chips: Vec<Chip>,
    paste_peek: Option<String>,
    paste_pills: Vec<(Bounds<Pixels>, String)>,
    mention_dismissed: bool,
    pub(super) mention_choices_ready: bool,
    placeholder: SharedString,
    /// A Settings field's placeholder is fainter, so it never reads as a typed value.
    faint_placeholder: bool,
    multiline: bool,
    /// Set on the chat composer, where the send key sends instead of starting a new line.
    sends_on_enter: bool,
    file_paste: Option<FilePaste>,
    submit_on_enter: bool,
    recalled_prompt: Option<usize>,
    masked: bool,
    max_bytes: Option<usize>,
    read_only: bool,
    reject_multiline_paste: bool,
    rejected_multiline: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    // The start of a wrapped row shares its byte offset with the previous row's end.
    caret_at_wrap_start: bool,
    marked_range: Option<Range<usize>>,
    /// Layout from the last paint, used for hit testing and IME placement.
    lines: Vec<Line>,
    line_height: Pixels,
    bounds: Option<Bounds<Pixels>>,
    /// Wrap width from the last paint. The next layout pass shapes with it.
    wrap_width: Option<Pixels>,
    is_selecting: bool,
    /// How far a single-line field is scrolled to the left, so the caret stays in view.
    scroll_x: Pixels,
    /// How far a multi-line field is scrolled down. The wheel moves it, and typing keeps the
    /// caret in view.
    scroll_y: Pixels,
    /// How far a multi-line field can scroll down, from the last paint.
    max_scroll_y: Pixels,
    /// Set by an edit or a caret move, so the next paint scrolls the caret into view. A wheel
    /// scroll leaves it unset, so the text stays where the wheel put it.
    reveal_caret: bool,
    /// The tallest a multi-line field grows before it scrolls. Unset, it grows with its text.
    max_height: Option<Pixels>,
    /// The paragraphs shaped by the last layout, reused while nothing that shapes them changed.
    shaped: RefCell<Option<Shaped>>,
}

/// What decides how the text is shaped. A layout with the same key is reused as it is.
#[derive(Clone, PartialEq)]
struct ShapeKey {
    content: String,
    placeholder: SharedString,
    marked: Option<Range<usize>>,
    width: Option<Pixels>,
    font: Font,
    font_size: Pixels,
    line_height: Pixels,
    color: Hsla,
}

/// The paragraphs shaped for one key, and their row count.
struct Shaped {
    key: ShapeKey,
    lines: Vec<Line>,
    rows: usize,
}

/// One paragraph of the input. Offsets are in display bytes; a masked input
/// displays one bullet per character.
#[derive(Clone)]
struct Line {
    start: usize,
    shaped: WrappedLine,
    top: Pixels,
}

struct CaretHit {
    offset: usize,
    wrap_start: bool,
}

impl CaretHit {
    fn plain(offset: usize) -> Self {
        Self {
            offset,
            wrap_start: false,
        }
    }
}

pub(super) const DRAFT_TOO_LARGE: &str = "That would make the draft too long.";

fn draft_fits(content: &str, chips: &[Chip]) -> bool {
    chips::expand(content, chips).len() <= MAX_COMPOSER_DRAFT_BYTES
}

pub(super) struct DraftTooLarge;

impl EventEmitter<DraftTooLarge> for TextInput {}
pub(crate) struct InputTooLarge;

/// Ctrl+X was pressed without a selection; only the chat composer uses it.
pub(super) struct CutWithoutSelection;

impl EventEmitter<InputEvent> for TextInput {}
impl EventEmitter<CutWithoutSelection> for TextInput {}
impl EventEmitter<InputTooLarge> for TextInput {}

impl TextInput {
    pub fn new(
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        multiline: bool,
        masked: bool,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            chips: Vec::new(),
            paste_peek: None,
            paste_pills: Vec::new(),
            mention_dismissed: true,
            mention_choices_ready: false,
            placeholder: placeholder.into(),
            faint_placeholder: false,
            multiline,
            sends_on_enter: false,
            file_paste: None,
            submit_on_enter: false,
            recalled_prompt: None,
            masked,
            max_bytes: None,
            read_only: false,
            reject_multiline_paste: false,
            rejected_multiline: false,
            selected_range: 0..0,
            selection_reversed: false,
            caret_at_wrap_start: false,
            marked_range: None,
            lines: Vec::new(),
            line_height: px(0.),
            bounds: None,
            wrap_width: None,
            is_selecting: false,
            scroll_x: px(0.),
            scroll_y: px(0.),
            max_scroll_y: px(0.),
            reveal_caret: false,
            max_height: None,
            shaped: RefCell::new(None),
        }
    }

    /// Makes the send key send here, as the chat composer does. Other multi-line fields take a
    /// line break for it.
    pub fn sends_on_enter(mut self) -> Self {
        self.focus_handle = self.focus_handle.tab_index(0).tab_stop(true);
        self.sends_on_enter = true;
        self
    }

    /// Caps a multi-line field at `height`. Taller text scrolls inside the field, as a textarea
    /// does, instead of growing past it.
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    pub(crate) fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.set_max_bytes(max_bytes);
        self
    }

    pub(crate) fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = Some(max_bytes);
    }

    /// Draws the placeholder as the mock's Settings fields do: muted at 70%.
    pub(crate) fn faint_placeholder(mut self) -> Self {
        self.faint_placeholder = true;
        self
    }

    pub(crate) fn tab_stop(mut self) -> Self {
        self.set_tab_stop(true);
        self
    }

    pub(crate) fn set_tab_stop(&mut self, enabled: bool) {
        self.focus_handle = self.focus_handle.clone().tab_index(0).tab_stop(enabled);
    }

    pub(crate) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub(super) fn expanded_text(&self) -> String {
        chips::expand(&self.content, &self.chips)
    }

    pub(super) fn has_chip(&self, token: &str) -> bool {
        self.chips.iter().any(|chip| chip.token() == token)
    }

    pub(super) fn mention(&self) -> Option<mentions::Mention> {
        if !self.sends_on_enter
            || self.mention_dismissed
            || !self.selected_range.is_empty()
            || self.marked_range.is_some()
        {
            return None;
        }
        mentions::at(&self.content, self.cursor_offset())
    }

    fn choosing_mention(&self) -> bool {
        self.mention_choices_ready && self.mention().is_some()
    }

    pub(super) fn dismiss_mention(&mut self, cx: &mut Context<Self>) -> bool {
        if self.mention().is_none() {
            return false;
        }
        self.mention_dismissed = true;
        cx.notify();
        true
    }

    pub(super) fn pick_mention(&mut self, kind: ChipKind, cx: &mut Context<Self>) {
        let Some(mention) = self.mention() else {
            return;
        };
        self.insert_draft_chip(kind, mention.range, cx);
    }

    /// The text shown while the field is empty. A runtime list's search names its list.
    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    /// Replace the text without emitting `Changed`; the owner decides whether
    /// the new text is an edit (drafts are switched, not typed).
    pub fn submit_on_enter(mut self) -> Self {
        self.submit_on_enter = true;
        self
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.rejected_multiline = false;
        if self.sends_on_enter {
            let draft = chips::parse(text);
            self.content = draft.text;
            self.chips = draft.chips;
        } else {
            self.content = text.to_owned();
        }
        self.mention_dismissed = true;
        self.paste_peek = None;
        self.recalled_prompt = None;
        self.scroll_y = px(0.);
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.invalidate_hit_layout();
        self.reveal_caret = true;
        cx.notify();
    }

    fn invalidate_hit_layout(&mut self) {
        self.caret_at_wrap_start = false;
        self.lines.clear();
        self.paste_pills.clear();
    }

    /// Replace `range_utf16`, or the selection, with `new_text` and report the change.
    fn replace_content(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let range = self.whole_chips(range);
        let caret = range.start + new_text.len();
        if self.replace_checked(range, new_text, cx) {
            self.finish_edit(caret, cx);
        } else if self.marked_range.take().is_some() {
            // A rejected commit must not leave the previous preedit marked.
            cx.notify();
        }
    }

    fn replace_checked(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.accepts_edit(range.len(), text.len(), cx) {
            return false;
        }
        let accepts = |old, new| new <= MAX_COMPOSER_DRAFT_BYTES || new < old;
        if !self.sends_on_enter {
            self.content.replace_range(range, text);
        } else if self.chips.is_empty() {
            let len = self.content.len() - range.len() + text.len();
            if !accepts(self.content.len(), len) {
                cx.emit(DraftTooLarge);
                return false;
            }
            self.content.replace_range(range, text);
        } else {
            let mut next = self.content.clone();
            next.replace_range(range, text);
            let len = chips::expand(&next, &self.chips).len();
            if len > MAX_COMPOSER_DRAFT_BYTES && !accepts(self.expanded_text().len(), len) {
                cx.emit(DraftTooLarge);
                return false;
            }
            self.content = next;
        }
        true
    }

    fn accepts_edit(&self, removed: usize, added: usize, cx: &mut Context<Self>) -> bool {
        if self.read_only {
            return false;
        }
        if self.max_bytes.is_some_and(|limit| {
            (self.content.len() - removed).saturating_add(added) > limit && added > removed
        }) {
            cx.emit(InputTooLarge);
            return false;
        }
        true
    }

    fn finish_edit(&mut self, caret: usize, cx: &mut Context<Self>) {
        self.invalidate_hit_layout();
        self.rejected_multiline = false;
        self.prune_chips();
        self.paste_peek = None;
        self.mention_dismissed = false;
        self.recalled_prompt = None;
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        self.reveal_caret = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn prune_chips(&mut self) {
        self.chips
            .retain(|chip| self.content.contains(chip.token()));
    }

    fn whole_chips(&self, mut selection: Range<usize>) -> Range<usize> {
        for (range, _) in chips::spans(&self.content, &self.chips) {
            if range.start < selection.end && selection.start < range.end {
                selection.start = selection.start.min(range.start);
                selection.end = selection.end.max(range.end);
            }
        }
        selection
    }

    fn chip_edge(&self, offset: usize) -> usize {
        chips::spans(&self.content, &self.chips)
            .into_iter()
            .find(|(range, _)| range.start < offset && offset < range.end)
            .map_or(offset, |(range, _)| {
                if offset - range.start < range.end - offset {
                    range.start
                } else {
                    range.end
                }
            })
    }

    fn delete_chip(&mut self, direction: DeleteDirection, cx: &mut Context<Self>) -> bool {
        if !self.selected_range.is_empty() || self.marked_range.is_some() || self.chips.is_empty() {
            return false;
        }
        let caret = self.cursor_offset();
        // The space added on insert still counts as immediately after the chip.
        let caret =
            if direction == DeleteDirection::Backward && self.content[..caret].ends_with(' ') {
                caret - 1
            } else {
                caret
            };
        if let Some((caret, _)) =
            chips::delete_token(&mut self.content, &self.chips, caret, direction)
        {
            self.finish_edit(caret, cx);
            true
        } else {
            false
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.chip_edge(offset);
        if self.cursor_offset() != offset {
            self.mention_dismissed = false;
        }
        self.reveal_caret = true;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.caret_at_wrap_start = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.chip_edge(offset);
        self.reveal_caret = true;
        self.caret_at_wrap_start = false;
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn apply_hit(&mut self, hit: CaretHit, extend: bool, cx: &mut Context<Self>) {
        if extend {
            self.select_to(hit.offset, cx);
        } else {
            self.move_to(hit.offset, cx);
        }
        self.caret_at_wrap_start = hit.wrap_start && self.cursor_offset() == hit.offset;
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn delete_back(&mut self, _: &DeleteBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.delete_chip(DeleteDirection::Backward, cx) {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_forward(&mut self, _: &DeleteForward, window: &mut Window, cx: &mut Context<Self>) {
        if self.delete_chip(DeleteDirection::Forward, cx) {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    pub(super) fn recall_prompt<'a>(
        &mut self,
        older: bool,
        prompts: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        let Some((at, text)) = recall_step(prompts, self.recalled_prompt, older) else {
            return;
        };
        self.set_text(text, cx);
        self.recalled_prompt = at;
        if older {
            self.move_to(0, cx);
        }
        cx.emit(InputEvent::Changed);
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline
            || self.choosing_mention()
            || self.sends_on_enter
                && self.marked_range.is_none()
                && (self.content.is_empty() || self.recalled_prompt.is_some())
                && !self.content[..self.selected_range.start].contains('\n')
        {
            cx.emit(InputEvent::Up);
            return;
        }
        self.refresh_hit_layout(window);
        self.apply_hit(self.vertical_target(-1), false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline
            || self.choosing_mention()
            || self.sends_on_enter
                && self.marked_range.is_none()
                && self.recalled_prompt.is_some()
                && !self.content[self.selected_range.end..].contains('\n')
        {
            cx.emit(InputEvent::Down);
            return;
        }
        self.refresh_hit_layout(window);
        self.apply_hit(self.vertical_target(1), false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_hit_layout(window);
        self.apply_hit(self.vertical_target(-1), true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_hit_layout(window);
        self.apply_hit(self.vertical_target(1), true, cx);
    }

    fn move_line_start(&mut self, _: &MoveLineStart, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_hit_layout(window);
        let target = self.line_bounds_at_cursor().0;
        self.apply_hit(
            CaretHit {
                offset: target,
                wrap_start: true,
            },
            false,
            cx,
        );
    }

    fn move_line_end(&mut self, _: &MoveLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_hit_layout(window);
        let target = self.line_bounds_at_cursor().1;
        self.move_to(target, cx);
    }

    pub(crate) fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn select_all(&mut self, _: &SelectAllText, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }

    fn copy(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        if !self.masked && !self.selected_range.is_empty() {
            let text = chips::expand(&self.content[self.selected_range.clone()], &self.chips);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn has_selected_text(&self) -> bool {
        !self.selected_range.is_empty() || self.marked_range.is_some()
    }

    fn cut(&mut self, _: &CutSelection, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            if !self.masked {
                let text = chips::expand(&self.content[self.selected_range.clone()], &self.chips);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            self.replace_text_in_range(None, "", window, cx);
        } else if !self.has_selected_text() {
            cx.emit(CutWithoutSelection);
        }
    }

    pub(super) fn on_file_paste(
        mut self,
        handler: impl Fn(PasteText, &mut Context<Self>) + 'static,
    ) -> Self {
        self.file_paste = Some(Box::new(handler));
        self
    }

    fn paste(&mut self, _: &PasteClipboard, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let item = cx.read_from_clipboard();
        if let Some(item) = item.as_ref().filter(|_| self.max_bytes.is_some()) {
            let bytes = item
                .entries()
                .iter()
                .fold(0_usize, |bytes, entry| match entry {
                    gpui::ClipboardEntry::String(text) => bytes.saturating_add(text.text().len()),
                    gpui::ClipboardEntry::Image(_) => bytes,
                });
            let range = self.whole_chips(
                self.marked_range
                    .clone()
                    .unwrap_or(self.selected_range.clone()),
            );
            if !self.accepts_edit(range.len(), bytes, cx) {
                return;
            }
        }
        let text = item.and_then(|item| item.text());
        if let Some(handler) = self.file_paste.as_ref().filter(|_| {
            self.marked_range.is_none()
                && prefs::current().paste_files
                && super::clipboard_files::available()
        }) {
            handler(
                PasteText {
                    content: self.content.clone(),
                    selection: self.selected_range.clone(),
                    text,
                },
                cx,
            );
        } else if let Some(text) = text {
            self.paste_text(&text, cx);
        }
    }

    pub(super) fn finish_file_paste(&mut self, saved: PasteText, cx: &mut Context<Self>) {
        if self.content == saved.content
            && self.selected_range == saved.selection
            && self.marked_range.is_none()
        {
            if let Some(text) = saved.text {
                self.paste_text(&text, cx);
            }
        }
    }

    fn insertion_range(&self) -> Range<usize> {
        self.whole_chips(
            self.marked_range
                .clone()
                .unwrap_or(self.selected_range.clone()),
        )
    }

    fn insert_draft_chip(
        &mut self,
        kind: ChipKind,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let mut next = self.chips.clone();
        let chip = Chip::new(kind, &next);
        let token = chip.token().to_owned();
        let mut content = self.content.clone();
        let caret = chips::insert_token(&mut content, range, &chip)?;
        next.push(chip);
        if !draft_fits(&content, &next) {
            cx.emit(DraftTooLarge);
            return None;
        }
        self.content = content;
        self.chips = next;
        self.finish_edit(caret, cx);
        Some(token)
    }

    /// Rejects multiline pastes rather than changing their contents.
    pub(crate) fn reject_multiline_paste(mut self) -> Self {
        self.reject_multiline_paste = true;
        self
    }

    pub(crate) fn rejected_multiline(&self) -> bool {
        self.rejected_multiline
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.reject_multiline_paste && !self.multiline {
            if text.contains(['\r', '\n']) {
                self.rejected_multiline = true;
                cx.notify();
            } else {
                self.replace_content(None, text, cx);
            }
            return;
        }
        let text = text.replace("\r\n", "\n");
        if self.sends_on_enter {
            if text.len() > MAX_COMPOSER_DRAFT_BYTES {
                cx.emit(DraftTooLarge);
                return;
            }
            if chips::is_large_paste(&text) {
                let range = self.insertion_range();
                self.insert_draft_chip(ChipKind::Paste { text }, range, cx);
                return;
            }
            self.replace_content(None, &text, cx);
        } else if self.multiline {
            self.replace_content(None, &text, cx);
        } else {
            self.replace_content(None, &text.replace('\n', " "), cx);
        }
    }

    pub(super) fn peeked_paste(&self) -> Option<(&Chip, &str)> {
        let token = self.paste_peek.as_deref()?;
        let chip = self.chips.iter().find(|chip| chip.token() == token)?;
        match &chip.kind {
            ChipKind::Paste { text } => Some((chip, text)),
            _ => None,
        }
    }

    pub(super) fn close_paste_peek(&mut self, cx: &mut Context<Self>) -> bool {
        if self.paste_peek.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    pub(super) fn apply_paste_peek(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some((chip, text)) = self.peeked_paste() else {
            return;
        };
        let Some(start) = self.content.find(chip.token()) else {
            return;
        };
        let end = start + chip.token().len();
        let caret = if expand {
            let text = text.to_owned();
            if !self.replace_checked(start..end, &text, cx) {
                return;
            }
            start + text.len()
        } else {
            let Some((caret, _)) = chips::delete_token(
                &mut self.content,
                &self.chips,
                end,
                DeleteDirection::Backward,
            ) else {
                return;
            };
            caret
        };
        self.finish_edit(caret, cx);
    }

    fn insert_newline(&mut self, _: &InsertNewline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    /// Enter. Sends in a single-line field, and in the chat composer when the device sends with
    /// Enter. Any other multi-line field takes a line break.
    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        self.send_or_newline(SendShortcut::Enter, window, cx);
    }

    /// Ctrl+Enter. Sends in a single-line field, and in the chat composer when the device sends
    /// with Ctrl+Enter. Any other multi-line field takes a line break.
    fn submit_with_control(
        &mut self,
        _: &SubmitWithControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_or_newline(SendShortcut::ControlEnter, window, cx);
    }

    /// Emits `Submit` when `key` is the key this field sends with, or the field is single-line.
    /// Otherwise the key starts a new line.
    fn send_or_newline(&mut self, key: SendShortcut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline
            || (self.submit_on_enter && key == SendShortcut::Enter)
            || (self.sends_on_enter && (prefs::send_shortcut() == key || self.choosing_mention()))
        {
            cx.emit(InputEvent::Submit);
        } else {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        if !event.modifiers.shift && self.bounds.is_some_and(|b| b.contains(&event.position)) {
            if let Some((_, token)) = self
                .paste_pills
                .iter()
                .find(|(bounds, _)| bounds.contains(&event.position))
            {
                self.mention_dismissed = true;
                self.paste_peek = Some(token.clone());
                cx.notify();
                return;
            }
        }
        self.close_paste_peek(cx);
        self.is_selecting = true;
        self.refresh_hit_layout(window);
        self.apply_hit(
            self.hit_at(self.local(event.position)),
            event.modifiers.shift,
            cx,
        );
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.refresh_hit_layout(window);
            self.apply_hit(self.hit_at(self.local(event.position)), true, cx);
        }
    }

    /// The wheel scrolls taller text while the text can still move that way. At either end the
    /// wheel goes on to the page around the field.
    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(self.line_height).y;
        let can_move = if delta > px(0.) {
            self.scroll_y > px(0.)
        } else {
            delta < px(0.) && self.scroll_y < self.max_scroll_y
        };
        if !can_move {
            return;
        }
        self.scroll_y = within(self.scroll_y - delta, self.max_scroll_y);
        cx.stop_propagation();
        cx.notify();
    }

    /// Window position to text position: bounds-relative, plus the scroll the text is shown at.
    fn local(&self, position: Point<Pixels>) -> Point<Pixels> {
        let scroll = self.scroll_for_mouse();
        match self.bounds {
            Some(bounds) => point(
                position.x - bounds.origin.x + scroll,
                position.y - bounds.origin.y + self.scroll_y,
            ),
            None => position,
        }
    }

    /// The horizontal scroll a mouse position must add back: none for a multi-line field.
    fn scroll_for_mouse(&self) -> Pixels {
        if self.multiline {
            px(0.)
        } else {
            self.scroll_x
        }
    }

    fn vertical_target(&self, rows: i32) -> CaretHit {
        let Some(caret) = self.cursor_point(&self.lines, self.line_height) else {
            return CaretHit {
                offset: self.cursor_offset(),
                wrap_start: self.caret_at_wrap_start,
            };
        };
        let y = caret.y + self.line_height * (rows as f32 + 0.5);
        let bottom = self
            .lines
            .last()
            .map_or(px(0.), |line| line.top + line.height(self.line_height));
        if y < px(0.) {
            return CaretHit::plain(0);
        }
        if y >= bottom {
            return CaretHit::plain(self.content.len());
        }
        self.hit_at(point(caret.x, y))
    }

    /// Refresh byte positions after an edit, using the field's last painted metrics.
    fn refresh_hit_layout(&mut self, window: &Window) {
        if !self.lines.is_empty() {
            return;
        }
        if let Some(shaped) = self.shaped.get_mut().as_ref() {
            let mut style = shaped.key.clone();
            style.width = self.wrap_width.filter(|_| self.multiline).or(style.width);
            self.line_height = style.line_height;
            self.lines = self.build_lines(window, &style);
        }
    }

    /// Content offsets of the wrapped row that holds the cursor.
    fn line_bounds_at_cursor(&self) -> (usize, usize) {
        let display = self.to_display(self.cursor_offset());
        let line = line_index_in(&self.lines, display);
        match line.and_then(|index| self.lines.get(index)) {
            Some(line) if !self.content.is_empty() => {
                let row = self
                    .cursor_point(&self.lines, self.line_height)
                    .map_or(px(0.), |point| point.y - line.top);
                let y = row + self.line_height * 0.5;
                let edge = |x| {
                    let index = line
                        .shaped
                        .closest_index_for_position(point(x, y), self.line_height)
                        .unwrap_or_else(|nearest| nearest);
                    self.to_content(line.start + index)
                };
                (edge(-Pixels::MAX), edge(Pixels::MAX))
            }
            _ => {
                let cursor = self.cursor_offset();
                let start = self.content[..cursor].rfind('\n').map_or(0, |at| at + 1);
                let end = self.content[cursor..]
                    .find('\n')
                    .map_or(self.content.len(), |at| cursor + at);
                (start, end)
            }
        }
    }

    fn to_display(&self, offset: usize) -> usize {
        if self.masked {
            self.content[..offset].chars().count() * MASK.len_utf8()
        } else {
            offset
        }
    }

    fn to_content(&self, offset: usize) -> usize {
        if self.masked {
            let index = offset / MASK.len_utf8();
            self.content
                .char_indices()
                .nth(index)
                .map_or(self.content.len(), |(byte, _)| byte)
        } else {
            self.content
                .floor_char_boundary(offset.min(self.content.len()))
        }
    }

    fn cursor_point(&self, lines: &[Line], line_height: Pixels) -> Option<Point<Pixels>> {
        let cursor = self.cursor_offset();
        if self.caret_at_wrap_start {
            let display = self.to_display(cursor);
            let line = &lines[line_index_in(lines, display)?];
            let at = display.saturating_sub(line.start);
            let wrap = line.shaped.wrap_boundaries().iter().position(|boundary| {
                line.shaped.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == at
            });
            if let Some(row) = wrap {
                return Some(point(px(0.), line.top + line_height * (row + 1) as f32));
            }
        }
        self.caret_in(lines, line_height, cursor)
    }

    /// Bounds-relative position of a content offset's caret in `lines`, which may be newer than
    /// the last paint.
    fn caret_in(
        &self,
        lines: &[Line],
        line_height: Pixels,
        offset: usize,
    ) -> Option<Point<Pixels>> {
        let display = self.to_display(offset);
        let line = lines.get(line_index_in(lines, display)?)?;
        let local = display.saturating_sub(line.start);
        let position = line.shaped.position_for_index(local, line_height)?;
        Some(point(position.x, position.y + line.top))
    }

    /// Caret closest to a bounds-relative position, including its side of a soft wrap.
    fn hit_at(&self, position: Point<Pixels>) -> CaretHit {
        if self.content.is_empty() || self.lines.is_empty() {
            return CaretHit::plain(0);
        }
        let index = self
            .lines
            .iter()
            .rposition(|line| position.y >= line.top)
            .unwrap_or(0);
        let line = &self.lines[index];
        let local = point(position.x, position.y - line.top);
        let within = line
            .shaped
            .closest_index_for_position(local, self.line_height)
            .unwrap_or_else(|nearest| nearest);
        let row = (local.y / self.line_height) as usize;
        let wrap_start = row
            .checked_sub(1)
            .and_then(|previous| line.shaped.wrap_boundaries().get(previous))
            .is_some_and(|boundary| {
                line.shaped.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == within
            });
        let display = line.start + within.min(line.shaped.text.len());
        CaretHit {
            offset: self.to_content(display),
            wrap_start,
        }
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        if let Some((range, _)) = chips::spans(&self.content, &self.chips)
            .into_iter()
            .find(|(range, _)| range.start < offset && offset <= range.end)
        {
            return range.start;
        }
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        if let Some((range, _)) = chips::spans(&self.content, &self.chips)
            .into_iter()
            .find(|(range, _)| range.contains(&offset))
        {
            return range.end;
        }
        self.content
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.content.len())
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        utf8_offset(&self.content, offset)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    /// Shape the current text with the field's metrics and track paragraph byte offsets.
    fn build_lines(&self, window: &Window, style: &ShapeKey) -> Vec<Line> {
        let text: SharedString = if self.content.is_empty() {
            self.placeholder.clone()
        } else if self.masked {
            self.content
                .chars()
                .map(|_| MASK)
                .collect::<String>()
                .into()
        } else {
            self.content.clone().into()
        };
        let base = TextRun {
            len: text.len(),
            font: style.font.clone(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let marked = if self.content.is_empty() {
            None
        } else {
            self.marked_range
                .as_ref()
                .map(|range| self.to_display(range.start)..self.to_display(range.end))
        };
        let runs = runs_for(text.len(), &base, marked);
        let shaped = window
            .text_system()
            .shape_text(text, style.font_size, &runs, style.width, None)
            .map(|lines| lines.into_iter().collect::<Vec<WrappedLine>>())
            .unwrap_or_default();
        let line_height = style.line_height;
        let mut start = 0;
        let mut top = px(0.);
        let mut built = Vec::with_capacity(shaped.len());
        for line in shaped {
            let rows = line.wrap_boundaries().len() + 1;
            let length = line.text.len();
            built.push(Line {
                start,
                shaped: line,
                top,
            });
            top += line_height * rows as f32;
            start += length + 1;
        }
        built
    }

    /// The key the paragraphs are shaped under at `width`.
    fn shape_key(&self, window: &Window, width: Option<Pixels>) -> ShapeKey {
        let style = window.text_style();
        let color = if self.content.is_empty() {
            let muted = Theme::for_appearance(window.appearance()).muted;
            if self.faint_placeholder {
                muted.opacity(0.7)
            } else {
                muted
            }
        } else {
            style.color
        };
        ShapeKey {
            content: self.content.clone(),
            placeholder: self.placeholder.clone(),
            marked: self.marked_range.clone(),
            // A single-line field never wraps; it scrolls instead.
            width: if self.multiline { width } else { None },
            font: style.font(),
            font_size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            color,
        }
    }

    /// The paragraphs shaped at `width`, and their row count. The last layout is kept while its
    /// key is unchanged, so a layout pass and the paint after it shape the text once.
    fn shaped(&self, window: &mut Window, width: Option<Pixels>) -> (Vec<Line>, usize) {
        let key = self.shape_key(window, width);
        let mut cache = self.shaped.borrow_mut();
        if let Some(shaped) = cache.as_ref().filter(|shaped| shaped.key == key) {
            return (shaped.lines.clone(), shaped.rows);
        }
        let lines = self.build_lines(window, &key);
        let line_height = key.line_height;
        let rows = lines.last().map_or(1, |line| {
            (line.top / line_height).round() as usize + line.shaped.wrap_boundaries().len() + 1
        });
        *cache = Some(Shaped {
            key,
            lines: lines.clone(),
            rows,
        });
        (lines, rows)
    }
}

/// The horizontal scroll that keeps the caret inside a single-line field of the given width.
// None for the index is the empty draft; None for the result means there is no next step.
fn recall_step<'a>(
    mut prompts: impl Iterator<Item = &'a str>,
    at: Option<usize>,
    older: bool,
) -> Option<(Option<usize>, &'a str)> {
    let next = match (at, older) {
        (None, true) => 0,
        (Some(at), true) => at + 1,
        (Some(0), false) => return Some((None, "")),
        (Some(at), false) => at - 1,
        (None, false) => return None,
    };
    Some((Some(next), prompts.nth(next)?))
}

fn scroll_to_caret(caret: Pixels, current: Pixels, width: Pixels) -> Pixels {
    let margin = px(2.);
    let visible = caret - current;
    if visible < px(0.) {
        caret
    } else if visible > width - margin {
        caret - (width - margin)
    } else {
        current
    }
}

/// The vertical scroll that keeps a caret row, from `top` to `bottom` in the text, inside a field
/// `height` tall. A row that is already in view keeps the scroll it has.
fn scroll_to_reveal(top: Pixels, bottom: Pixels, current: Pixels, height: Pixels) -> Pixels {
    if top < current {
        top
    } else if bottom > current + height {
        bottom - height
    } else {
        current
    }
}

/// `value` held between zero and `max`.
fn within(value: Pixels, max: Pixels) -> Pixels {
    if value < px(0.) {
        px(0.)
    } else if value > max {
        max
    } else {
        value
    }
}

/// The width a measured field wraps at, when the layout gives one.
fn definite(space: AvailableSpace) -> Option<Pixels> {
    match space {
        AvailableSpace::Definite(width) => Some(width),
        _ => None,
    }
}

/// The paragraph that holds a display offset. Past the end, the last paragraph.
fn line_index_in(lines: &[Line], display: usize) -> Option<usize> {
    lines
        .iter()
        .position(|line| display <= line.start + line.shaped.text.len())
        .or_else(|| lines.len().checked_sub(1))
}

/// The UTF-8 byte offset of a UTF-16 offset inside `text`. Offsets inside a
/// character round up to its end, so the result is always a char boundary.
fn utf8_offset(text: &str, utf16: usize) -> usize {
    let mut utf8 = 0;
    let mut units = 0;
    for ch in text.chars() {
        if units >= utf16 {
            break;
        }
        units += ch.len_utf16();
        utf8 += ch.len_utf8();
    }
    utf8
}

/// Splits one base run around a marked (IME composition) range.
fn runs_for(length: usize, base: &TextRun, marked: Option<Range<usize>>) -> Vec<TextRun> {
    if length == 0 {
        return Vec::new();
    }
    let Some(marked) = marked.filter(|range| range.start < range.end && range.end <= length) else {
        return vec![TextRun {
            len: length,
            ..base.clone()
        }];
    };
    vec![
        TextRun {
            len: marked.start,
            ..base.clone()
        },
        TextRun {
            len: marked.end - marked.start,
            underline: Some(UnderlineStyle {
                color: Some(base.color),
                thickness: px(1.),
                wavy: false,
            }),
            ..base.clone()
        },
        TextRun {
            len: length - marked.end,
            ..base.clone()
        },
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

impl Line {
    fn height(&self, line_height: Pixels) -> Pixels {
        line_height * (self.shaped.wrap_boundaries().len() + 1) as f32
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_content(range_utf16, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let range = self.whole_chips(range);
        if !self.replace_checked(range.clone(), new_text, cx) {
            return;
        }
        self.invalidate_hit_layout();
        self.prune_chips();
        self.mention_dismissed = false;
        self.recalled_prompt = None;
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        self.selected_range = new_selected_range_utf16
            .as_ref()
            // The selection is relative to the new text, not to the whole document.
            .map(|selected| {
                utf8_offset(new_text, selected.start)..utf8_offset(new_text, selected.end)
            })
            .map(|selected| selected.start + range.start..selected.end + range.start)
            .unwrap_or_else(|| {
                let caret = range.start + new_text.len();
                caret..caret
            });
        self.selection_reversed = false;
        self.reveal_caret = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.refresh_hit_layout(window);
        let range = self.range_from_utf16(&range_utf16);
        let position = if range.start == self.cursor_offset() {
            self.cursor_point(&self.lines, self.line_height)
        } else {
            self.caret_in(&self.lines, self.line_height, range.start)
        };
        let caret = position?;
        Some(Bounds::new(
            point(
                bounds.left() + caret.x - self.scroll_for_mouse(),
                bounds.top() + caret.y - self.scroll_y,
            ),
            size(px(2.), self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.refresh_hit_layout(window);
        // Only a point inside the field maps to text; the text is then read at its scrolled place.
        self.bounds?.localize(&position)?;
        Some(self.offset_to_utf16(self.hit_at(self.local(position)).offset))
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .w_full()
            // A multi-line field fills the box it sits in, so a click anywhere in the box focuses it.
            .when(self.multiline, |root| root.h_full())
            .on_action(cx.listener(Self::delete_back))
            .on_action(cx.listener(Self::delete_forward))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::move_line_start))
            .on_action(cx.listener(Self::move_line_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::insert_newline))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::submit_with_control))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .child(InputElement { input: cx.entity() })
    }
}

/// The paint pass: shapes paragraphs at the real width, paints selection and
/// caret, and records the layout for the next event.
struct InputElement {
    input: Entity<TextInput>,
}

struct InputPrepaint {
    lines: Vec<Line>,
    line_height: Pixels,
    selections: Vec<PaintQuad>,
    chips: Vec<(Bounds<Pixels>, Option<ChipKind>)>,
    paste_pills: Vec<(Bounds<Pixels>, String, gpui::Hitbox)>,
    cursor: Option<PaintQuad>,
    scroll_x: Pixels,
    scroll_y: Pixels,
    max_scroll_y: Pixels,
}

impl IntoElement for InputElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for InputElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !self.input.read(cx).multiline {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }
        // A multi-line field fills the box it sits in. In a box that grows with its text, it
        // measures its text instead, up to its maximum height.
        style.size.height = relative(1.).into();
        let input = self.input.clone();
        let layout = window.request_measured_layout(style, move |known, available, window, cx| {
            let field = input.read(cx);
            // The width the layout gives this field. Before the width is known, the text is
            // measured at the width it was last painted at, so the estimate matches the paint.
            let width = known.width.or(definite(available.width));
            // A sizing pass can hand the field no width, or only the padding of an empty box
            // around it. Wrapping there makes every glyph a row and grows the field to its
            // maximum, so the text wraps only at its own width or its painted one, and only
            // when that is at least a pixel wide. Without either it is measured unwrapped.
            let real = |width: Pixels| (width >= px(1.)).then_some(width);
            let wrap = known
                .width
                .and_then(real)
                .or(field.wrap_width.and_then(real));
            let (_, rows) = field.shaped(window, wrap);
            let mut height = line_height * rows as f32;
            if let Some(max) = field.max_height {
                if height > max {
                    height = max;
                }
            }
            Size {
                width: width.unwrap_or(px(0.)),
                height: known.height.unwrap_or(height),
            }
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let line_height = window.line_height();
        let (lines, _) = input.shaped(window, Some(bounds.size.width));
        let viewport = bounds.size.height;
        let content = lines
            .last()
            .map_or(px(0.), |line| line.top + line.height(line_height));
        let max_scroll_y = if content > viewport {
            content - viewport
        } else {
            px(0.)
        };
        let caret = input.cursor_point(&lines, line_height);
        let mut scroll_y = within(input.scroll_y, max_scroll_y);
        if input.reveal_caret {
            if let Some(caret) = caret {
                let revealed = scroll_to_reveal(caret.y, caret.y + line_height, scroll_y, viewport);
                scroll_y = within(revealed, max_scroll_y);
            }
        }
        let scroll_x = if input.multiline {
            px(0.)
        } else {
            scroll_to_caret(
                caret.map_or(px(0.), |position| position.x),
                input.scroll_x,
                bounds.size.width,
            )
        };
        let mut selections = Vec::new();
        let mut cursor = None;
        let caret_color = window.text_style().color;
        if input.selected_range.is_empty() {
            if let Some(position) = caret {
                cursor = Some(fill(
                    Bounds::new(
                        point(
                            bounds.left() + position.x - scroll_x,
                            bounds.top() + position.y - scroll_y,
                        ),
                        size(px(1.5), line_height),
                    ),
                    caret_color,
                ));
            }
        } else {
            let selection = hsla(0.6, 0.8, 0.6, 0.35);
            let start = input.to_display(input.selected_range.start);
            let end = input.to_display(input.selected_range.end);
            for line in &lines {
                let line_end = line.start + line.shaped.text.len();
                if line_end < start || line.start > end {
                    continue;
                }
                let local_start = start.max(line.start) - line.start;
                let local_end = end.min(line_end) - line.start;
                let from = line.shaped.position_for_index(local_start, line_height);
                let to = line.shaped.position_for_index(local_end, line_height);
                let (Some(from), Some(to)) = (from, to) else {
                    continue;
                };
                let rows = ((to.y - from.y) / line_height).round() as usize;
                for row in 0..=rows {
                    let top = line.top + from.y + line_height * row as f32;
                    let x0 = if row == 0 { from.x } else { px(0.) };
                    let x1 = if row == rows {
                        to.x
                    } else {
                        line.shaped.width()
                    };
                    if x1 > x0 {
                        selections.push(fill(
                            Bounds::new(
                                point(bounds.left() + x0 - scroll_x, bounds.top() + top - scroll_y),
                                size(x1 - x0, line_height),
                            ),
                            selection,
                        ));
                    }
                }
            }
        }
        let mut chips = Vec::new();
        let mut paste_pills = Vec::new();
        for (range, chip) in chips::spans(&input.content, &input.chips) {
            let from = input.caret_in(&lines, line_height, range.start);
            let to = input.caret_in(&lines, line_height, range.end);
            let (Some(from), Some(to)) = (from, to) else {
                continue;
            };
            let Some(line) = lines.get(line_index_in(&lines, range.start).unwrap_or(0)) else {
                continue;
            };
            let rows = ((to.y - from.y) / line_height).round() as usize;
            for row in 0..=rows {
                let left = if row == 0 { from.x } else { px(0.) };
                let right = if row == rows {
                    to.x
                } else {
                    line.shaped.width()
                };
                if right <= left {
                    continue;
                }
                let pill = Bounds::new(
                    point(
                        bounds.left() + left + px(0.5) - scroll_x,
                        bounds.top() + from.y + line_height * row as f32 + px(1.) - scroll_y,
                    ),
                    size(right - left - px(1.), line_height - px(2.)),
                );
                if matches!(chip.kind, ChipKind::Paste { .. }) {
                    let hitbox = window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        window.insert_hitbox(pill, gpui::HitboxBehavior::Normal)
                    });
                    paste_pills.push((pill, chip.token().to_owned(), hitbox));
                }
                chips.push((pill, (row == 0).then(|| chip.kind.clone())));
            }
        }
        InputPrepaint {
            lines,
            chips,
            paste_pills,
            line_height,
            selections,
            cursor,
            scroll_x,
            scroll_y,
            max_scroll_y,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        // The text is clipped to the field, so taller text scrolls inside it.
        let theme = Theme::for_appearance(window.appearance());
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (pill, _) in &prepaint.chips {
                window.paint_quad(gpui::quad(
                    *pill,
                    px(6.),
                    crate::motion::mix(theme.content, theme.text, 0.09),
                    px(1.),
                    theme.text.opacity(0.09),
                    gpui::BorderStyle::default(),
                ));
            }
            for selection in prepaint.selections.drain(..) {
                window.paint_quad(selection);
            }
            // Keep the insertion caret at the start of an empty field without
            // painting it over the first glyph of the placeholder.
            let placeholder_gap = if self.input.read(cx).content.is_empty() {
                px(3.)
            } else {
                px(0.)
            };
            for line in &prepaint.lines {
                let origin = point(
                    bounds.origin.x - prepaint.scroll_x + placeholder_gap,
                    bounds.origin.y + line.top - prepaint.scroll_y,
                );
                line.shaped
                    .paint(
                        origin,
                        prepaint.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            }
            for (pill, kind) in prepaint.chips.drain(..) {
                if let Some(kind) = kind {
                    paint_chip_face(pill, &kind, theme, window, cx);
                }
            }
            if focus_handle.is_focused(window) {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
        });
        let paste_pills = prepaint
            .paste_pills
            .drain(..)
            .map(|(bounds, token, hitbox)| {
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                (bounds, token)
            })
            .collect();
        let lines = std::mem::take(&mut prepaint.lines);
        let line_height = prepaint.line_height;
        let scroll_x = prepaint.scroll_x;
        let scroll_y = prepaint.scroll_y;
        let max_scroll_y = prepaint.max_scroll_y;
        self.input.update(cx, |input, _| {
            input.lines = lines;
            input.paste_pills = paste_pills;
            input.line_height = line_height;
            input.bounds = Some(bounds);
            input.wrap_width = Some(bounds.size.width);
            input.scroll_x = scroll_x;
            input.scroll_y = scroll_y;
            input.max_scroll_y = max_scroll_y;
            input.reveal_caret = false;
        });
    }
}

pub(crate) fn paint_chip_face(
    pill: Bounds<Pixels>,
    kind: &ChipKind,
    theme: Theme,
    window: &mut Window,
    _cx: &mut App,
) {
    // Agents are names only: no icon, and their token has no em space for one.
    if matches!(kind, ChipKind::Agent { .. }) {
        return;
    }
    let x = pill.left() + px(2.);
    let y = pill.top() + (pill.size.height - px(12.)) / 2.;
    let mut path = gpui::PathBuilder::stroke(px(0.95));
    // The desktop's file-code glyph at 12px, within the token's leading em space.
    let at = |a: f32, b: f32| point(x + px(a * 0.5), y + px(b * 0.5));
    if matches!(kind, ChipKind::Quote { .. }) {
        // Keep a clear gap before the label's opening quote.
        for x in [-2., 7.] {
            path.move_to(at(x + 5., 20.));
            path.line_to(at(x + 8., 17.));
            path.line_to(at(x + 10., 12.));
            path.line_to(at(x + 10., 6.));
            path.line_to(at(x + 3., 6.));
            path.line_to(at(x + 3., 13.));
            path.line_to(at(x + 10., 13.));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, theme.muted);
        }
        return;
    }
    path.move_to(at(6., 2.));
    for (a, b) in [
        (14., 2.),
        (20., 8.),
        (20., 20.),
        (18., 22.),
        (6., 22.),
        (4., 20.),
        (4., 4.),
        (6., 2.),
    ] {
        path.line_to(at(a, b));
    }
    path.move_to(at(14., 2.));
    path.line_to(at(14., 8.));
    path.line_to(at(20., 8.));
    if matches!(kind, ChipKind::File { .. } | ChipKind::Editor { .. }) {
        for (a, b) in [(10., 12.), (14., 12.)] {
            let step = if a == 10. { -2. } else { 2. };
            path.move_to(at(a, b));
            path.line_to(at(a + step, b + 2.));
            path.line_to(at(a, b + 4.));
        }
    }
    if matches!(kind, ChipKind::Paste { .. }) {
        for y in [12., 16.] {
            path.move_to(at(8., y));
            path.line_to(at(16., y));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, theme.secondary);
    }
}

#[cfg(test)]
mod tests {
    use super::{recall_step, scroll_to_reveal, utf8_offset, ChipKind, DeleteDirection, TextInput};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn typing_at_picking_and_backspacing_a_file(cx: &mut TestAppContext) {
        let input = cx.new(|cx| TextInput::new(cx, "", true, false).sends_on_enter());
        input.update(cx, |input, cx| {
            input.replace_content(None, "Read @pipe#12-20", cx);
            assert_eq!(input.mention().unwrap().range, 5..16);
            let file = ChipKind::File {
                path: "research/pipeline.py".into(),
                lines: Some((12, 20)),
            };
            input.pick_mention(file.clone(), cx);
            input.replace_content(None, "@pipe#12-20", cx);
            input.pick_mention(file, cx);
            assert_eq!(input.chips.len(), 2);
            assert_eq!(input.chips[0].label(), "research/pipeline.py · L12–20");
            assert_eq!(input.chips[1].label(), "research/pipeline.py · L12–20");
            assert_ne!(input.chips[1].token(), input.chips[0].token());
            let first = input.chips[0].clone();
            assert!(input.delete_chip(DeleteDirection::Backward, cx));
            assert_eq!(input.chips.as_slice(), &[first]);
        });
    }

    #[gpui::test]
    fn sending_uses_markdown_instead_of_display_tokens(cx: &mut TestAppContext) {
        let composer = cx.new(super::super::Composer::new);
        composer.update(cx, |composer, cx| {
            composer.input.update(cx, |input, cx| {
                input.replace_content(None, "Ask @ve", cx);
                input.pick_mention(
                    ChipKind::Agent {
                        name: "Vega".into(),
                    },
                    cx,
                );
                input.replace_content(None, "to check it.", cx);
            });
            assert_eq!(composer.text(cx), "Ask **`@Vega`** to check it.");
        });
    }
    use crate::theme::px;

    #[gpui::test]
    fn paste_peek_actions_and_prompt_recall(cx: &mut TestAppContext) {
        let input = cx.new(|cx| TextInput::new(cx, "", true, false).sends_on_enter());
        input.update(cx, |input, cx| {
            let short = "Quick check: ";
            let long = (1..=13)
                .map(|n| format!("Line {n}"))
                .collect::<Vec<_>>()
                .join("\n");
            input.paste_text(short, cx);
            assert_eq!(input.text(), short);
            input.paste_text(&long, cx);
            assert_eq!(input.chips.len(), 1);

            let sent = input.expanded_text();
            input.set_text("", cx);
            input.recall_prompt(true, [sent.as_str()].into_iter(), cx);
            assert!(matches!(&input.chips[0].kind, ChipKind::Paste { text } if text == &long));
            input.paste_peek = Some(input.chips[0].token().to_owned());
            input.apply_paste_peek(true, cx);
            assert_eq!(input.text().trim_end(), format!("{short}{long}"));
            assert!(input.chips.is_empty());

            input.set_text(short, cx);
            input.paste_text(&long, cx);
            input.paste_peek = Some(input.chips[0].token().to_owned());
            input.apply_paste_peek(false, cx);
            assert_eq!(input.text(), short);
            assert!(input.peeked_paste().is_none());
        });
    }

    #[test]
    fn recall_walks_back_and_returns_to_an_empty_draft() {
        let step = |at, older| recall_step(["Newest", "Older"].into_iter(), at, older);
        assert_eq!(step(None, true), Some((Some(0), "Newest")));
        assert_eq!(step(Some(0), true), Some((Some(1), "Older")));
        assert_eq!(step(Some(1), true), None);
        assert_eq!(step(Some(1), false), Some((Some(0), "Newest")));
        assert_eq!(step(Some(0), false), Some((None, "")));
    }

    #[gpui::test]
    fn hit_offsets_cannot_split_a_utf8_character(cx: &mut TestAppContext) {
        let input = cx.new(|cx| TextInput::new(cx, "", true, false));
        input.update(cx, |input, cx| {
            input.set_text("éx", cx);
            let hit = input.to_content(1);
            input.move_to(hit, cx);
            input.replace_content(None, "!", cx);
            assert_eq!(input.text(), "!éx");
        });
    }

    #[test]
    fn utf16_offsets_map_to_utf8_boundaries_of_the_text() {
        // 漢 is one UTF-16 unit and three UTF-8 bytes; 😀 is two units and four bytes.
        assert_eq!(utf8_offset("漢字", 0), 0);
        assert_eq!(utf8_offset("漢字", 1), 3);
        assert_eq!(utf8_offset("漢字", 2), 6);
        assert_eq!(utf8_offset("a😀b", 3), 5);
        assert_eq!(utf8_offset("ab", 9), 2);
    }

    #[test]
    fn a_caret_row_outside_the_view_is_brought_in_from_either_edge() {
        let height = px(100.);
        assert_eq!(scroll_to_reveal(px(20.), px(40.), px(30.), height), px(20.));
        assert_eq!(
            scroll_to_reveal(px(120.), px(140.), px(0.), height),
            px(40.)
        );
        assert_eq!(scroll_to_reveal(px(10.), px(30.), px(0.), height), px(0.));
    }
}
