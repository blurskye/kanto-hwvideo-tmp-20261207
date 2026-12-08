//! Prompt input adapter, not another renderer/editor or execution owner.
mod access;
pub(crate) use access::{AccessReply, AccessRequest, AccessSelection};
#[cfg(test)]
mod tests;

use super::editor::Editor;
use super::events::TabId;
use super::palette::slash_command;
use super::projection::UiIntent;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

#[derive(Clone, Copy)]
pub(super) enum AgentMove {
    Next,
    Previous,
    Main,
    Child(usize),
}

/// One composer sequence keeps the child numbering it started with.
#[derive(PartialEq, Eq)]
pub(super) struct AgentPick {
    pub tab: TabId,
    pub selection: u64,
    pub root: String,
    pub main: i64,
    pub children: Vec<i64>,
}
impl AgentPick {
    pub fn intent(&self, movement: AgentMove, current: i64) -> Option<UiIntent> {
        let target = match movement {
            AgentMove::Main => self.main,
            AgentMove::Child(index) => *self.children.get(index)?,
            AgentMove::Next | AgentMove::Previous => {
                let all: Vec<_> = std::iter::once(self.main)
                    .chain(self.children.iter().copied())
                    .collect();
                let at = all.iter().position(|chat| *chat == current)?;
                let step = if matches!(movement, AgentMove::Next) {
                    1
                } else {
                    all.len() - 1
                };
                all[(at + step) % all.len()]
            }
        };
        Some(UiIntent::OpenChat(target))
    }
}

#[derive(Default)]
pub(crate) struct PromptInput {
    pub consumed: bool,
    pub edited: bool,
    pub intent: Option<UiIntent>,
}

/// Caller resolves shared shortcuts and overlay/workbench focus first. Ordinary
/// prompt input never stops a run, starts HTTP work, or reconstructs the Editor.
pub(crate) fn handle_event(
    editor: &mut Editor,
    event: &Event,
    width: u16,
    has_attachments: bool,
) -> PromptInput {
    let revision = editor.revision();
    let mut result = PromptInput::default();
    match event {
        Event::Paste(text) => {
            editor.insert(text);
            result.consumed = true;
        }
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            let control = key.modifiers.contains(KeyModifiers::CONTROL);
            let alt = key.modifiers.contains(KeyModifiers::ALT);
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            result.consumed = true;
            match key.code {
                KeyCode::Char('z') if control && !alt && shift => editor.redo(),
                KeyCode::Char('z') if control && !alt => editor.undo(),
                KeyCode::Char('y') if control && !alt => editor.redo(),
                KeyCode::Char('a') if control && !alt => editor.home(),
                KeyCode::Char('e') if control && !alt => editor.end(),
                // Ctrl+J is a conventional LF on terminals lacking enhanced
                // Shift+Enter reporting. Both are explicit newlines, not sends.
                KeyCode::Char('j') if control && !alt => editor.insert("\n"),
                KeyCode::Enter if shift || alt => editor.insert("\n"),
                KeyCode::Enter if !control => {
                    if !editor.text().trim().is_empty() || has_attachments {
                        result.intent = Some(UiIntent::Send);
                    }
                }
                KeyCode::Backspace => editor.backspace(),
                KeyCode::Delete => editor.delete(),
                KeyCode::Left => editor.left(),
                KeyCode::Right => editor.right(),
                KeyCode::Up => editor.vertical(-1, width.max(1)),
                KeyCode::Down => editor.vertical(1, width.max(1)),
                KeyCode::Home => editor.home(),
                KeyCode::Char(c)
                    if !key.modifiers.intersects(
                        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                    ) =>
                {
                    editor.insert(&c.to_string());
                }
                // Esc/Ctrl+C/End/PageUp/PageDown belong to shared focus/reading
                // dispatch. In particular End must retain follow-latest behavior.
                _ => result.consumed = false,
            }
        }
        _ => {}
    }
    result.edited = editor.revision() != revision;
    result
}

/// Observe only an unfinished leading command token at the current end caret.
/// Root may open/filter suggestions after input; this never mutates the draft.
pub(crate) fn slash_suggestion(editor: &Editor) -> Option<&str> {
    let text = editor.text();
    (editor.cursor_byte() == text.len()
        && text.starts_with('/')
        && !text.chars().any(char::is_whitespace))
    .then_some(text)
}

/// Complete the leading token in a single undoable edit.
pub(crate) fn complete_slash(editor: &mut Editor, name: &str, source_revision: u64) -> bool {
    if editor.revision() != source_revision {
        return false;
    }
    let Some(token) = slash_suggestion(editor) else {
        return false;
    };
    if !slash_command(name)
        || !name
            .to_ascii_lowercase()
            .starts_with(&token.to_ascii_lowercase())
    {
        return false;
    }
    editor.replace_range(0..editor.text().len(), &format!("{name} "))
}
