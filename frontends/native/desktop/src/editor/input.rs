//! Input to the open file: keys, mouse, wheel and the input method. Each one becomes one change to
//! the shared buffer. The buffer decides what the change does and keeps the history for undo.

use super::{
    text_area::{byte_at, column_of},
    EditorTab,
};
use gpui::{
    actions, prelude::*, Bounds, ClipboardItem, Context, Div, EntityInputHandler, KeyBinding,
    MouseDownEvent, Pixels, Point, ScrollWheelEvent, Stateful, UTF16Selection, Window,
};
use kanto_frontend_shared::editor::{Buffer, BufferError, Motion, Selection};
use std::ops::Range;

actions!(
    kanto_editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveLineStart,
        MoveLineEnd,
        MovePageUp,
        MovePageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectLineStart,
        SelectLineEnd,
        SelectPageUp,
        SelectPageDown,
        DeleteBack,
        DeleteForward,
        InsertNewline,
        InsertTab,
        SelectAll,
        CopySelection,
        CutSelection,
        PasteClipboard,
        Undo,
        Redo,
        Save,
        CancelPrompt,
        GoToDefinition,
        TriggerCompletion,
        TogglePanel,
        GoToFile,
        ToggleTree,
    ]
);

/// Key bindings for the code editor. Bound once at startup in `main`.
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some("CodeEditor && !CodeTerminal");
    vec![
        KeyBinding::new("left", MoveLeft, context),
        KeyBinding::new("right", MoveRight, context),
        KeyBinding::new("up", MoveUp, context),
        KeyBinding::new("down", MoveDown, context),
        KeyBinding::new("home", MoveLineStart, context),
        KeyBinding::new("end", MoveLineEnd, context),
        KeyBinding::new("pageup", MovePageUp, context),
        KeyBinding::new("pagedown", MovePageDown, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new("shift-pageup", SelectPageUp, context),
        KeyBinding::new("shift-pagedown", SelectPageDown, context),
        KeyBinding::new("backspace", DeleteBack, context),
        KeyBinding::new("delete", DeleteForward, context),
        KeyBinding::new("enter", InsertNewline, context),
        KeyBinding::new("tab", InsertTab, context),
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("ctrl-c", CopySelection, context),
        KeyBinding::new("ctrl-x", CutSelection, context),
        KeyBinding::new("ctrl-v", PasteClipboard, context),
        KeyBinding::new("ctrl-z", Undo, context),
        KeyBinding::new("ctrl-y", Redo, context),
        KeyBinding::new("ctrl-shift-z", Redo, context),
        KeyBinding::new("ctrl-s", Save, context),
        KeyBinding::new("escape", CancelPrompt, context),
        KeyBinding::new("f12", GoToDefinition, context),
        KeyBinding::new("ctrl-space", TriggerCompletion, context),
        KeyBinding::new("ctrl-j", TogglePanel, Some("CodeEditor || CodeTerminal")),
        KeyBinding::new("ctrl-p", GoToFile, context),
        KeyBinding::new("ctrl-shift-b", ToggleTree, context),
    ]
}

/// Attach the editor's key actions to its root element.
pub fn bind_actions(
    root: Stateful<Div>,
    reviewing_disk: bool,
    cx: &mut Context<EditorTab>,
) -> Stateful<Div> {
    let root = root
        .on_action(cx.listener(|this, _: &CancelPrompt, window, cx| this.escape(window, cx)))
        .on_action(cx.listener(|this, _: &TogglePanel, window, cx| this.toggle_panel(window, cx)))
        .on_action(cx.listener(|this, _: &GoToFile, window, cx| this.open_quick(window, cx)))
        .on_action(cx.listener(|this, _: &ToggleTree, _, cx| this.toggle_tree(cx)));
    if reviewing_disk {
        return root;
    }

    root.on_action(
        cx.listener(|this, _: &MoveLeft, _, cx| this.move_caret(Motion::Left, false, cx)),
    )
    .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.move_caret(Motion::Right, false, cx)))
    .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_caret(Motion::Up, false, cx)))
    .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_caret(Motion::Down, false, cx)))
    .on_action(
        cx.listener(|this, _: &MoveLineStart, _, cx| this.move_caret(Motion::Home, false, cx)),
    )
    .on_action(cx.listener(|this, _: &MoveLineEnd, _, cx| this.move_caret(Motion::End, false, cx)))
    .on_action(
        cx.listener(|this, _: &MovePageUp, _, cx| this.move_caret(Motion::PageUp, false, cx)),
    )
    .on_action(
        cx.listener(|this, _: &MovePageDown, _, cx| this.move_caret(Motion::PageDown, false, cx)),
    )
    .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.move_caret(Motion::Left, true, cx)))
    .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.move_caret(Motion::Right, true, cx)))
    .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_caret(Motion::Up, true, cx)))
    .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_caret(Motion::Down, true, cx)))
    .on_action(
        cx.listener(|this, _: &SelectLineStart, _, cx| this.move_caret(Motion::Home, true, cx)),
    )
    .on_action(cx.listener(|this, _: &SelectLineEnd, _, cx| this.move_caret(Motion::End, true, cx)))
    .on_action(
        cx.listener(|this, _: &SelectPageUp, _, cx| this.move_caret(Motion::PageUp, true, cx)),
    )
    .on_action(
        cx.listener(|this, _: &SelectPageDown, _, cx| this.move_caret(Motion::PageDown, true, cx)),
    )
    .on_action(cx.listener(|this, _: &DeleteBack, _, cx| this.delete(true, cx)))
    .on_action(cx.listener(|this, _: &DeleteForward, _, cx| this.delete(false, cx)))
    .on_action(cx.listener(|this, _: &InsertNewline, _, cx| this.enter(cx)))
    .on_action(cx.listener(|this, _: &InsertTab, _, cx| this.tab(cx)))
    .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
    .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_selection(cx)))
    .on_action(cx.listener(|this, _: &CutSelection, _, cx| this.cut_selection(cx)))
    .on_action(cx.listener(|this, _: &PasteClipboard, _, cx| this.paste(cx)))
    .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
    .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
    .on_action(cx.listener(|this, _: &Save, _, cx| this.save_active(cx)))
    .on_action(cx.listener(|this, _: &GoToDefinition, _, cx| this.go_to_definition(cx)))
    .on_action(cx.listener(|this, _: &TriggerCompletion, _, cx| this.trigger_completion(cx)))
}

impl EditorTab {
    /// Run one change to the open file and keep the caret in view. A refused change is shown as a
    /// notice, and the text stays as it was.
    pub(super) fn apply(
        &mut self,
        change: impl FnOnce(&mut Buffer) -> Result<(), BufferError>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.reviewing_disk() {
            return false;
        }
        let rows = self.rows();
        let columns = self.columns();
        let mut applied = false;
        if let Some(buffer) = self.active_buffer_mut() {
            buffer.view.visible_lines = rows;
            match change(&mut *buffer) {
                Ok(()) => {
                    // The shared reveal scrolls sideways at a fixed width, so keep its column and
                    // let reveal_column follow the measured width.
                    let left = buffer.view.left_column;
                    buffer.reveal_primary();
                    buffer.view.left_column = left;
                    reveal_column(buffer, columns);
                    applied = true;
                }
                Err(error) => crate::toast::show(error.to_string(), cx),
            }
        }
        if applied {
            self.language_edited(cx);
        }
        cx.notify();
        applied
    }

    fn move_caret(&mut self, motion: Motion, extend: bool, cx: &mut Context<Self>) {
        // While the completion list is open, the up and down arrows move through it.
        if !extend && self.completion_open() && matches!(motion, Motion::Up | Motion::Down) {
            let delta = if matches!(motion, Motion::Up) { -1 } else { 1 };
            self.move_completion(delta, cx);
            return;
        }
        self.apply(|buffer| buffer.move_selection(motion, extend), cx);
    }

    fn delete(&mut self, backward: bool, cx: &mut Context<Self>) {
        self.apply(|buffer| buffer.delete(buffer.revision(), backward), cx);
    }

    /// Enter takes the selected completion while the list is open, and otherwise starts a line.
    fn enter(&mut self, cx: &mut Context<Self>) {
        if self.completion_open() {
            self.accept_completion(cx);
        } else {
            self.insert("\n", cx);
        }
    }

    /// Tab takes the selected completion while the list is open, and otherwise inserts a tab.
    fn tab(&mut self, cx: &mut Context<Self>) {
        if self.completion_open() {
            self.accept_completion(cx);
        } else {
            self.insert("\t", cx);
        }
    }

    /// Escape closes the prompt, disk review, branch picker, or code-help popups.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_prompt.is_some() {
            self.cancel_close(cx);
        } else if !self.cancel_disk_review(window, cx) {
            if self.git.picker_open {
                self.close_branch_picker(cx);
            } else {
                self.dismiss_popups(cx);
            }
        }
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.apply(
            |buffer| {
                if buffer.composing() {
                    buffer.commit_composition(text)
                } else {
                    buffer.insert(buffer.revision(), text)
                }
            },
            cx,
        );
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.apply(
            |buffer| {
                let end = buffer.len();
                buffer.select(vec![Selection {
                    anchor: 0,
                    head: end,
                }])
            },
            cx,
        );
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.apply(|buffer| buffer.undo(buffer.revision()).map(|_| ()), cx);
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        self.apply(|buffer| buffer.redo(buffer.revision()).map(|_| ()), cx);
    }

    fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut_selection(&mut self, cx: &mut Context<Self>) {
        let mut cut = None;
        self.apply(
            |buffer| {
                cut = buffer.cut_primary()?;
                Ok(())
            },
            cx,
        );
        if let Some(text) = cut {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert(&text, cx);
        }
    }

    fn selected_text(&self) -> Option<String> {
        let buffer = self.active_buffer()?;
        let range = buffer.selections().first()?.range();
        (!range.is_empty()).then(|| buffer.slice(range))
    }

    /// A press places the caret. With Shift held, it extends the selection from the old caret.
    pub(super) fn press_text(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus);
        self.selecting = true;
        self.point_selection(event.position, event.modifiers.shift, cx);
    }

    /// A drag with the button held extends the selection to the pointer.
    pub(super) fn drag_selection(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.selecting {
            self.point_selection(position, true, cx);
        }
    }

    fn point_selection(&mut self, position: Point<Pixels>, extend: bool, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry.get() else {
            return;
        };
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let head = byte_at(buffer, geometry, position);
        let anchor = if extend {
            buffer
                .selections()
                .first()
                .map_or(head, |selection| selection.anchor)
        } else {
            head
        };
        self.apply(
            move |buffer| buffer.select(vec![Selection { anchor, head }]),
            cx,
        );
    }

    /// The wheel moves the view by whole lines, keeping the fraction of a line it has moved.
    pub(super) fn scroll_text(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry.get() else {
            return;
        };
        let delta = event.delta.pixel_delta(geometry.line_height);
        let lines = -f64::from(f32::from(delta.y) / f32::from(geometry.line_height));
        if let Some(buffer) = self.active_buffer_mut() {
            let last = buffer.line_count().saturating_sub(1) as f64;
            let top =
                (buffer.view.top_line as f64 + buffer.view.top_fraction + lines).clamp(0., last);
            buffer.view.top_line = top.floor() as usize;
            buffer.view.top_fraction = top - top.floor();
        }
        self.clear_hover(cx);
        self.drive(cx);
        cx.notify();
    }
}

/// The input method and typed text. Typed chars arrive here, not as key actions.
impl EntityInputHandler for EditorTab {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (text, _, _) = composed_text(self.active_buffer()?)?;
        let range = utf16_range_to_bytes(&text, &range_utf16);
        actual_range.replace(bytes_to_utf16(&text, range.start)..bytes_to_utf16(&text, range.end));
        Some(text.get(range)?.to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let buffer = self.active_buffer()?;
        let selection = *buffer.selections().first()?;
        let text = buffer.source();
        let range = selection.range();
        if buffer.composing() {
            let start = bytes_to_utf16(&text, range.start);
            let selected = self.ime_selection.clone()?;
            return Some(UTF16Selection {
                range: start + selected.start..start + selected.end,
                reversed: false,
            });
        }
        Some(UTF16Selection {
            range: bytes_to_utf16(&text, range.start)..bytes_to_utf16(&text, range.end),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let buffer = self.active_buffer()?;
        if !buffer.composing() {
            return None;
        }
        let start = bytes_to_utf16(&buffer.source(), buffer.selections().first()?.range().start);
        Some(start..start + buffer.preedit().encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_preedit();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = range_utf16 else {
            self.ime_selection = None;
            self.insert(text, cx);
            return;
        };
        let Some(edit) = self
            .active_buffer()
            .and_then(|buffer| ime_edit(buffer, Some(range), text, ImeEditKind::Commit))
        else {
            return;
        };
        let caret = edit.range.start + edit.inserted_at + text.len();
        self.ime_selection = None;
        self.apply(
            |buffer| {
                buffer.cancel_composition();
                buffer.replace_range(edit.range, &edit.text)?;
                buffer.select(vec![Selection::caret(caret)])
            },
            cx,
        );
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self
            .active_buffer()
            .and_then(|buffer| ime_edit(buffer, range_utf16, text, ImeEditKind::Mark))
        else {
            return;
        };
        let offset = bytes_to_utf16(&edit.text, edit.inserted_at);
        let end = text.encode_utf16().count();
        let selected = new_selected_range.unwrap_or(end..end);
        let start = selected.start.min(end);
        let selected = start..selected.end.clamp(start, end);
        let bytes = utf16_range_to_bytes(text, &selected);
        let selected =
            offset + bytes_to_utf16(text, bytes.start)..offset + bytes_to_utf16(text, bytes.end);
        if self.apply(
            |buffer| {
                if let Some((range, preedit)) = edit.settle {
                    buffer.cancel_composition();
                    buffer.replace_range(range, &preedit)?;
                }
                if buffer.selections().first().map(|s| s.range()) != Some(edit.range.clone()) {
                    buffer.cancel_composition();
                    buffer.select(vec![Selection {
                        anchor: edit.range.start,
                        head: edit.range.end,
                    }])?;
                }
                buffer.start_composition();
                buffer.update_composition(edit.text);
                Ok(())
            },
            cx,
        ) {
            self.ime_selection = Some(selected);
        }
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.caret.get()
    }

    fn character_index_for_point(
        &mut self,
        _position: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl EditorTab {
    pub(super) fn cancel_preedit(&mut self) {
        self.ime_selection = None;
        if let Some(buffer) = self.active_buffer_mut() {
            buffer.cancel_composition();
        }
    }
}

/// The source range to replace and that range's preview with the IME edit applied.
struct ImeEdit {
    range: Range<usize>,
    text: String,
    inserted_at: usize,
    settle: Option<(Range<usize>, String)>,
}

enum ImeEditKind {
    Commit,
    Mark,
}

fn composed_text(buffer: &Buffer) -> Option<(String, Range<usize>, Range<usize>)> {
    let mut text = buffer.source();
    let source = buffer.selections().first()?.range();
    let mut marked = source.clone();
    if buffer.composing() {
        text.replace_range(source.clone(), buffer.preedit());
        marked.end = marked.start + buffer.preedit().len();
    }
    Some((text, source, marked))
}

fn ime_edit(
    buffer: &Buffer,
    range: Option<Range<usize>>,
    replacement: &str,
    kind: ImeEditKind,
) -> Option<ImeEdit> {
    let (mut text, source, marked) = composed_text(buffer)?;
    let range = range
        .map(|range| utf16_range_to_bytes(&text, &range))
        .unwrap_or_else(|| marked.clone());
    text.get(range.clone())?;
    if !buffer.composing() {
        return Some(ImeEdit {
            range,
            text: replacement.to_owned(),
            inserted_at: 0,
            settle: None,
        });
    }

    let before_mark = range.start < marked.start && range.end <= marked.start;
    let after_mark = range.start >= marked.end && range.end > marked.end;
    if matches!(kind, ImeEditKind::Mark) && (before_mark || after_mark) {
        // Commit the old preedit separately so the next commit cannot replace the gap.
        let preedit = buffer.preedit();
        let range = if preedit.is_empty() && after_mark {
            // Cancelling an empty preedit restores its original selection's text.
            source.end + (range.start - marked.end)..source.end + (range.end - marked.end)
        } else {
            range
        };
        return Some(ImeEdit {
            range,
            text: replacement.to_owned(),
            inserted_at: 0,
            settle: (!preedit.is_empty()).then(|| (source, preedit.to_owned())),
        });
    }

    // Map the union of the old mark and the requested edit back to the source.
    // The tentative replacement keeps any bytes in that union outside the edit.
    let start = range.start.min(marked.start);
    let end = marked.end.max(range.end);
    let source_end = source.end + (end - marked.end);
    let inserted_at = range.start - start;
    let new_end = end - range.len() + replacement.len();
    text.replace_range(range, replacement);
    Some(ImeEdit {
        range: start..source_end,
        text: text.get(start..new_end)?.to_owned(),
        inserted_at,
        settle: None,
    })
}

/// The byte at a UTF-16 offset. An offset past the end gives the end.
fn utf16_to_bytes(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += ch.len_utf16();
    }
    text.len()
}

fn utf16_range_to_bytes(text: &str, range: &Range<usize>) -> Range<usize> {
    utf16_to_bytes(text, range.start)..utf16_to_bytes(text, range.end)
}

fn bytes_to_utf16(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .map_or(0, |prefix| prefix.encode_utf16().count())
}

/// Keep the caret's column in view. The shared buffer reveals up to its own width, so a narrower
/// code area scrolls here, by the columns it paints.
fn reveal_column(buffer: &mut Buffer, columns: usize) {
    let Some(selection) = buffer.selections().first().copied() else {
        return;
    };
    let span = buffer.line_range(buffer.position(selection.head).0);
    let mut line = buffer.slice(span.clone());
    let mut caret = selection.head - span.start;
    // The caret is painted after the composed text, so the view follows that caret.
    if buffer.composing() {
        let preedit = buffer.preedit();
        let at = caret.min(line.len());
        line.insert_str(at, preedit);
        caret = at + preedit.len();
    }
    let column = column_of(&line, caret);
    let left = buffer.view.left_column;
    if column < left {
        buffer.view.left_column = column;
    } else if column >= left + columns {
        buffer.view.left_column = column + 1 - columns;
    }
}
