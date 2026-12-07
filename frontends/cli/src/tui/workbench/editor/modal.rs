//! A bounded Vim grammar over the retained shared Buffer, not another text/Undo engine.
use super::{handle_input, Buffer, BufferError, Motion, Selection};
use crossterm::{
    cursor::SetCursorStyle,
    event::{Event, KeyCode, KeyModifiers},
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual => "VISUAL",
            Self::VisualLine => "VISUAL LINE",
        }
    }
}
pub(in super::super) struct Modal {
    pub mode: Mode,
    enabled: bool,
    // Visual head is the included grapheme, independent of Buffer's exclusive end.
    visual: Option<(usize, usize)>,
    count: usize,
    operator: Option<char>,
    register: Option<(String, bool)>,
    pub command: Option<String>,
}
pub(in super::super) enum Action {
    None,
    Save,
    Close,
    Notice(String),
}
impl Default for Modal {
    fn default() -> Self {
        Self {
            mode: Mode::Insert,
            enabled: false,
            visual: None,
            count: 0,
            operator: None,
            register: None,
            command: None,
        }
    }
}
impl Modal {
    /// Changes grammar only. Selection/source/Undo/preedit are never replaced.
    /// Parent applies a matched saved-settings ACK to every retained file owner.
    pub fn set_vim(&mut self, enabled: bool, buffer: &Buffer) -> Result<(), BufferError> {
        if buffer.composing() {
            return Err(BufferError::Composing);
        }
        if self.enabled != enabled {
            self.enabled = enabled;
            self.mode = if enabled { Mode::Normal } else { Mode::Insert };
            self.visual = None;
            self.command = None;
            self.reset_grammar();
        }
        Ok(())
    }
    pub fn label(&self) -> &'static str {
        if self.enabled {
            self.mode.label()
        } else {
            "PLAIN"
        }
    }
    pub fn cursor_style(&self) -> SetCursorStyle {
        if self.mode == Mode::Insert || self.command.is_some() {
            SetCursorStyle::SteadyBar
        } else {
            SetCursorStyle::SteadyBlock
        }
    }
    pub fn caret(&self, buffer: &Buffer) -> usize {
        self.visual
            .map(|(_, head)| head)
            .unwrap_or(buffer.selections()[0].head)
    }
    pub fn reveal(&self, buffer: &mut Buffer) {
        let line = buffer.position(self.caret(buffer)).0;
        let height = buffer.view.visible_lines.clamp(1, 160);
        if line < buffer.view.top_line {
            buffer.view.top_line = line;
            buffer.view.top_fraction = 0.0;
        } else if line >= buffer.view.top_line + height {
            buffer.view.top_line = line + 1 - height;
            buffer.view.top_fraction = 0.0;
        }
    }
    pub fn reset_grammar(&mut self) {
        self.count = 0;
        self.operator = None;
    }
    pub fn before_search(&mut self, buffer: &mut Buffer) -> Result<(), BufferError> {
        self.reset_grammar();
        if self.visual.is_some() {
            let head = self.caret(buffer);
            self.normal(buffer, head)?;
        }
        Ok(())
    }
    pub fn handle(
        &mut self,
        event: &Event,
        buffer: &mut Buffer,
        locked: bool,
    ) -> Result<Action, BufferError> {
        if !self.enabled {
            let navigation = matches!(event, Event::Key(key) if matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End | KeyCode::PageUp | KeyCode::PageDown | KeyCode::Esc) || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('a')));
            if locked && !navigation {
                return Ok(blocked());
            }
            if matches!(event, Event::Key(key) if key.code == KeyCode::Esc) && buffer.composing() {
                return Err(BufferError::Composing);
            }
            handle_input(event, buffer)?;
            return Ok(Action::None);
        }
        if let Some(command) = &mut self.command {
            match event {
                Event::Key(key) if key.code == KeyCode::Esc => self.command = None,
                Event::Key(key) if key.code == KeyCode::Enter => {
                    let command = self.command.take().expect("command form");
                    return Ok(match command.trim() {
                        "w" => Action::Save,
                        "q" => Action::Close,
                        _ => Action::Notice(format!(
                            "Unsupported editor command :{command} · supported: :w, :q"
                        )),
                    });
                }
                _ => super::super::files::edit_field(command, event, 128),
            }
            return Ok(Action::None);
        }
        let Event::Key(key) = event else {
            if self.mode == Mode::Insert && matches!(event, Event::Paste(_)) {
                if locked {
                    return Ok(blocked());
                }
                handle_input(event, buffer)?;
            }
            return Ok(Action::None);
        };
        if key.code == KeyCode::Esc {
            // Never destroy an in-progress platform composition to change modes.
            if buffer.composing() {
                return Err(BufferError::Composing);
            }
            if self.mode == Mode::Insert {
                let head = buffer.selections()[0].head;
                if head > buffer.line_range(buffer.position(head).0).start {
                    buffer.move_selection(Motion::Left, false)?;
                }
            }
            let caret = self.caret(buffer);
            self.normal(buffer, caret)?;
            return Ok(Action::None);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Char('r' | 'z' | 'y' | 'Z')) {
            if locked {
                return Ok(blocked());
            }
            if key.code == KeyCode::Char('z') && !key.modifiers.contains(KeyModifiers::SHIFT) {
                buffer.undo(buffer.revision())?;
            } else {
                buffer.redo(buffer.revision())?;
            }
            if self.mode != Mode::Insert {
                let head = buffer.selections()[0].head;
                self.normal(buffer, head)?;
            }
            return Ok(Action::None);
        }
        if self.mode == Mode::Insert {
            let movement = matches!(
                key.code,
                KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::PageUp
                    | KeyCode::PageDown
            ) || (ctrl && key.code == KeyCode::Char('a'));
            if locked && !movement {
                return Ok(blocked());
            }
            handle_input(event, buffer)?;
            return Ok(Action::None);
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return Ok(Action::None);
        }
        if buffer.composing() {
            return Err(BufferError::Composing);
        }
        if let KeyCode::Char(c @ '0'..='9') = key.code {
            if self.operator.is_some() {
                self.reset_grammar();
                return Ok(Action::Notice(
                    "Put the count before the command (for example 2dd).".into(),
                ));
            }
            if c != '0' || self.count > 0 {
                self.count = (self.count * 10 + c.to_digit(10).unwrap() as usize).min(999);
                return Ok(Action::None);
            }
        }
        let count = self.count.max(1);
        let explicit_count = self.count > 0;
        // Only doubled line operators are supported. Unknown grammar never edits.
        if let Some(operator) = self.operator.take() {
            self.count = 0;
            if key.code == KeyCode::Char(operator) {
                if operator == 'g' {
                    let target = buffer
                        .line_range(if explicit_count { count - 1 } else { 0 })
                        .start;
                    self.move_to(buffer, target)?;
                } else {
                    if operator == 'd' && locked {
                        return Ok(blocked());
                    }
                    let head = self.caret(buffer);
                    let line = buffer.position(head).0;
                    let last = (line + count - 1).min(buffer.line_count() - 1);
                    let range = whole_lines(buffer, line, last);
                    self.capture(buffer, range.clone(), true);
                    if operator == 'd' {
                        self.remove_lines(buffer, range)?;
                    }
                }
            }
            return Ok(Action::None);
        }
        if matches!(key.code, KeyCode::Char('g'))
            || (self.mode == Mode::Normal && matches!(key.code, KeyCode::Char('d' | 'y')))
        {
            if let KeyCode::Char(c) = key.code {
                self.operator = Some(c);
            }
            return Ok(Action::None);
        }
        self.count = 0;
        let head = normal_head(buffer, self.caret(buffer));
        let line = buffer.position(head).0;
        let range = buffer.line_range(line);
        let motion = match key.code {
            KeyCode::Char('h') | KeyCode::Left => Some(Motion::Left),
            KeyCode::Char('l') | KeyCode::Right => Some(Motion::Right),
            KeyCode::Char('j') | KeyCode::Down => Some(Motion::Down),
            KeyCode::Char('k') | KeyCode::Up => Some(Motion::Up),
            KeyCode::Char('0') | KeyCode::Home => Some(Motion::Home),
            KeyCode::Char('$') | KeyCode::End => Some(Motion::End),
            KeyCode::PageUp => Some(Motion::PageUp),
            KeyCode::PageDown => Some(Motion::PageDown),
            _ => None,
        };
        if let Some(motion) = motion {
            buffer.select(vec![Selection::caret(head)])?;
            for _ in 0..count {
                buffer.move_selection(motion, false)?;
                // h/l do not cross newlines, including a CRLF pair.
                let next = buffer.selections()[0].head;
                if matches!(motion, Motion::Left | Motion::Right) && buffer.position(next).0 != line
                {
                    buffer.select(vec![Selection::caret(if matches!(motion, Motion::Left) {
                        range.start
                    } else {
                        last_grapheme(buffer, line)
                    })])?;
                    break;
                }
            }
            let target = buffer.selections()[0].head;
            self.move_to(buffer, target)?;
            return Ok(Action::None);
        }
        match key.code {
            KeyCode::Char('G') => {
                let line = if explicit_count {
                    (count - 1).min(buffer.line_count() - 1)
                } else {
                    buffer.line_count() - 1
                };
                let target = buffer.line_range(line).start;
                self.move_to(buffer, target)?;
            }
            KeyCode::Char(c @ ('w' | 'b' | 'e')) => {
                let target = word_target(buffer, head, c, count);
                self.move_to(buffer, target)?;
            }
            KeyCode::Char('v' | 'V') => {
                let mode = if key.code == KeyCode::Char('V') {
                    Mode::VisualLine
                } else {
                    Mode::Visual
                };
                if self.mode == mode {
                    self.normal(buffer, head)?;
                } else {
                    self.mode = mode;
                    self.visual = Some((self.visual.map(|v| v.0).unwrap_or(head), head));
                    self.move_to(buffer, head)?;
                }
            }
            KeyCode::Char('y' | 'd') if self.visual.is_some() => {
                if key.code == KeyCode::Char('d') && locked {
                    return Ok(blocked());
                }
                let selected = buffer.selections()[0].range();
                self.capture(buffer, selected.clone(), self.mode == Mode::VisualLine);
                if key.code == KeyCode::Char('d') {
                    if self.mode == Mode::VisualLine {
                        self.remove_lines(buffer, selected)?;
                    } else {
                        self.remove(buffer, selected)?;
                    }
                } else {
                    self.normal(buffer, selected.start)?;
                }
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if locked {
                    return Ok(blocked());
                }
                let selected = if self.visual.is_some() {
                    buffer.selections()[0].range()
                } else {
                    let text = buffer.slice(head..range.end);
                    head..head
                        + text
                            .graphemes(true)
                            .take(count)
                            .map(str::len)
                            .sum::<usize>()
                };
                self.capture(buffer, selected.clone(), self.mode == Mode::VisualLine);
                if self.mode == Mode::VisualLine {
                    self.remove_lines(buffer, selected)?;
                } else {
                    self.remove(buffer, selected)?;
                }
            }
            KeyCode::Char('p' | 'P') => {
                if locked {
                    return Ok(blocked());
                }
                if let Some((text, linewise)) = self.register.clone() {
                    // Refuse oversized repetition before allocating or changing selection.
                    if text.len().saturating_mul(count)
                        > kanto_contracts::projects::editor::MAX_FILE_BYTES
                    {
                        return Err(BufferError::TooLarge);
                    }
                    let before = key.code == KeyCode::Char('P');
                    let (target, content) = if self.visual.is_some() {
                        let target = buffer.selections()[0];
                        let content = if linewise && self.mode == Mode::VisualLine {
                            visual_line_paste(buffer, target.range(), &text, count)?
                        } else {
                            text.repeat(count)
                        };
                        (target, content)
                    } else if linewise {
                        let newline = newline(buffer);
                        let start = if before {
                            range.start
                        } else {
                            whole_lines(buffer, line, line).end
                        };
                        // The register keeps its own final delimiter, which can differ
                        // from the buffer's in mixed-ending text.
                        let delimiter = if text.ends_with("\r\n") {
                            "\r\n"
                        } else if text.ends_with('\n') {
                            "\n"
                        } else {
                            newline
                        };
                        let mut line_text = text;
                        if !line_text.ends_with('\n') {
                            line_text.push_str(newline);
                        }
                        let mut content = line_text.repeat(count);
                        if !before
                            && start == buffer.len()
                            && range.end == start
                            && !range.is_empty()
                        {
                            content.insert_str(0, newline);
                            if let Some(kept) = content.strip_suffix(delimiter).map(str::len) {
                                content.truncate(kept);
                            }
                        }
                        (Selection::caret(start), content)
                    } else {
                        (
                            Selection::caret(if before {
                                head
                            } else {
                                next_grapheme(buffer, head).min(range.end)
                            }),
                            text.repeat(count),
                        )
                    };
                    let start = target.range().start;
                    buffer.select(vec![target])?;
                    buffer.insert(buffer.revision(), &content)?;
                    self.normal(buffer, start)?;
                }
            }
            KeyCode::Char('u') => {
                if locked {
                    return Ok(blocked());
                }
                for _ in 0..count {
                    if !buffer.undo(buffer.revision())? {
                        break;
                    }
                }
                let target = buffer.selections()[0].head;
                self.normal(buffer, target)?;
            }
            KeyCode::Char(c @ ('i' | 'a' | 'I' | 'A' | 'o' | 'O')) if self.mode == Mode::Normal => {
                if locked {
                    return Ok(blocked());
                }
                match c {
                    // i deliberately preserves explicit Find/multicursor selections.
                    'i' => {}
                    'a' => buffer.select(vec![Selection::caret(
                        next_grapheme(buffer, head).min(range.end),
                    )])?,
                    'I' => {
                        let text = buffer.slice(range.clone());
                        let offset = text
                            .grapheme_indices(true)
                            .find(|(_, g)| !g.chars().all(char::is_whitespace))
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        buffer.select(vec![Selection::caret(range.start + offset)])?;
                    }
                    'A' => buffer.select(vec![Selection::caret(range.end)])?,
                    'o' | 'O' => {
                        let start = if c == 'O' { range.start } else { range.end };
                        let newline = newline(buffer).to_owned();
                        buffer.select(vec![Selection::caret(start)])?;
                        buffer.insert(buffer.revision(), &newline)?;
                        if c == 'O' {
                            buffer.select(vec![Selection::caret(start)])?;
                        }
                    }
                    _ => unreachable!(),
                }
                self.mode = Mode::Insert;
                self.visual = None;
                buffer.reveal_primary();
            }
            KeyCode::Char(':') if self.mode == Mode::Normal => self.command = Some(String::new()),
            _ => {}
        }
        Ok(Action::None)
    }
    fn capture(&mut self, buffer: &Buffer, range: std::ops::Range<usize>, linewise: bool) {
        if !range.is_empty() {
            self.register = Some((buffer.slice(range), linewise));
        } else if linewise {
            self.register = Some((newline(buffer).into(), true));
        }
    }
    fn remove_lines(
        &mut self,
        buffer: &mut Buffer,
        mut range: std::ops::Range<usize>,
    ) -> Result<(), BufferError> {
        if range.end == buffer.len()
            && range.start > 0
            && !buffer.slice(range.clone()).ends_with('\n')
        {
            let line = buffer.position(range.start).0;
            range.start = buffer.line_range(line.saturating_sub(1)).end;
        }
        self.remove(buffer, range)
    }
    fn remove(
        &mut self,
        buffer: &mut Buffer,
        range: std::ops::Range<usize>,
    ) -> Result<(), BufferError> {
        let start = range.start;
        if !range.is_empty() {
            buffer.select(vec![Selection {
                anchor: start,
                head: range.end,
            }])?;
            buffer.delete(buffer.revision(), false)?;
        }
        self.normal(buffer, start)
    }
    fn normal(&mut self, buffer: &mut Buffer, head: usize) -> Result<(), BufferError> {
        self.mode = Mode::Normal;
        self.visual = None;
        self.reset_grammar();
        self.move_to(buffer, head)
    }
    fn move_to(&mut self, buffer: &mut Buffer, head: usize) -> Result<(), BufferError> {
        let head = normal_head(buffer, head);
        let selection = if let Some((anchor, _)) = self.visual {
            self.visual = Some((anchor, head));
            let range = if self.mode == Mode::VisualLine {
                whole_lines(
                    buffer,
                    buffer.position(anchor.min(head)).0,
                    buffer.position(anchor.max(head)).0,
                )
            } else {
                anchor.min(head)..next_grapheme(buffer, anchor.max(head))
            };
            Selection {
                anchor: range.start,
                head: range.end,
            }
        } else {
            Selection::caret(head)
        };
        // Reveal the included head, not the exclusive edge on the following line.
        buffer.select(vec![Selection::caret(head)])?;
        buffer.reveal_primary();
        buffer.select(vec![selection])
    }
}
fn visual_line_paste(
    buffer: &Buffer,
    range: std::ops::Range<usize>,
    text: &str,
    count: usize,
) -> Result<String, BufferError> {
    let delimiter = if range.is_empty() {
        ""
    } else {
        let previous = buffer.previous_grapheme_boundary(range.end);
        match buffer.grapheme_at(previous).0.as_ref() {
            "\r\n" => "\r\n",
            "\n" => "\n",
            _ => "",
        }
    };
    let register_end = if text.ends_with("\r\n") {
        "\r\n"
    } else if text.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let line = &text[..text.len() - register_end.len()];
    let separator = if !register_end.is_empty() {
        register_end
    } else if !delimiter.is_empty() {
        delimiter
    } else {
        newline(buffer)
    };
    let ending = if !delimiter.is_empty() {
        delimiter
    } else if range.end < buffer.len() {
        separator
    } else {
        register_end
    };
    let repeats = count.saturating_sub(1);
    let size = line
        .len()
        .saturating_mul(count)
        .saturating_add(separator.len().saturating_mul(repeats))
        .saturating_add(ending.len());
    if size > kanto_contracts::projects::editor::MAX_FILE_BYTES {
        return Err(BufferError::TooLarge);
    }
    let mut content = String::with_capacity(size);
    for i in 0..count {
        content.push_str(line);
        content.push_str(if i < repeats { separator } else { ending });
    }
    Ok(content)
}

fn normal_head(buffer: &Buffer, head: usize) -> usize {
    let line = buffer.position(head.min(buffer.len())).0;
    let range = buffer.line_range(line);
    if range.is_empty() {
        range.start
    } else if head >= range.end {
        buffer.previous_grapheme_boundary(range.end)
    } else {
        buffer.grapheme_floor(head)
    }
}
fn blocked() -> Action {
    Action::Notice("Still saving · F3 checks".into())
}
fn whole_lines(buffer: &Buffer, first: usize, last: usize) -> std::ops::Range<usize> {
    buffer.line_range(first).start..if last + 1 < buffer.line_count() {
        buffer.line_range(last + 1).start
    } else {
        buffer.len()
    }
}
fn last_grapheme(buffer: &Buffer, line: usize) -> usize {
    let range = buffer.line_range(line);
    buffer
        .slice(range.clone())
        .grapheme_indices(true)
        .next_back()
        .map(|(i, _)| range.start + i)
        .unwrap_or(range.start)
}
fn next_grapheme(buffer: &Buffer, byte: usize) -> usize {
    let line = buffer.position(byte).0;
    let end = whole_lines(buffer, line, line).end;
    byte + buffer
        .slice(byte..end)
        .graphemes(true)
        .next()
        .map(str::len)
        .unwrap_or(0)
}
pub(super) fn newline(buffer: &Buffer) -> &'static str {
    let end = buffer.line_range(0).end;
    let through = if buffer.line_count() > 1 {
        buffer.line_range(1).start
    } else {
        end
    };
    if buffer.slice(end..through) == "\r\n" {
        "\r\n"
    } else {
        "\n"
    }
}
fn word_class(grapheme: &str) -> u8 {
    if grapheme.chars().all(char::is_whitespace) {
        0
    } else if grapheme.chars().any(|c| c.is_alphanumeric() || c == '_') {
        1
    } else {
        2
    }
}

fn word_target(buffer: &Buffer, head: usize, direction: char, count: usize) -> usize {
    if buffer.len() == 0 {
        return 0;
    }
    let mut byte = if head == buffer.len() {
        buffer.previous_grapheme_boundary(head)
    } else {
        buffer.grapheme_floor(head)
    };
    let reverse = direction == 'b';
    let mut graphemes = buffer.graphemes_from(byte, reverse, word_class).peekable();
    let mut class = if reverse {
        0
    } else {
        graphemes.next().expect("nonempty word motion").1
    };
    for _ in 0..count {
        if direction != 'w' {
            let Some((next, next_class)) = graphemes.next() else {
                break;
            };
            (byte, class) = (next, next_class);
        }
        if direction == 'w' {
            while let Some((next, _)) = graphemes.next_if(|&(_, candidate)| candidate == class) {
                byte = next;
            }
            // Skip spaces separately so the next word can have the same
            // class as the word we started in.
            while let Some((next, _)) = graphemes.next_if(|&(_, candidate)| candidate == 0) {
                byte = next;
            }
            if let Some((next, next_class)) = graphemes.next() {
                (byte, class) = (next, next_class);
            } else {
                break;
            }
        } else {
            while class == 0 {
                let Some(next) = graphemes.next() else {
                    return byte;
                };
                (byte, class) = next;
            }
            while let Some((next, _)) = graphemes.next_if(|&(_, candidate)| candidate == class) {
                byte = next;
            }
        }
    }
    byte
}

#[cfg(test)]
mod tests;
