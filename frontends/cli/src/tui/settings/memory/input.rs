use super::*;

impl Owner {
    pub(super) fn input(&mut self, event: &Event, pin: Option<&ModelPin>) -> Option<Action> {
        if let Event::Key(key) = event {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
                return Some(Action::Quit);
            }
            if let Some(sent) = self.confirm_delete.take() {
                match key.code {
                    KeyCode::Char('y') => return Some(Action::Request(Operation::Submit(sent))),
                    KeyCode::Esc | KeyCode::Char('n') => self.status.clear(),
                    _ => self.confirm_delete = Some(sent),
                }
                return None;
            }
            if key.code == KeyCode::Esc {
                return self.escape();
            }
        }
        if self.pending.is_some() {
            return None;
        }
        if self.saved.is_none() {
            // Nothing is loaded, so only reading again can help.
            let retry = matches!(event, Event::Key(key) if key.code == KeyCode::F(5));
            return retry.then(|| {
                Action::Request(Operation::Load {
                    query: String::new(),
                })
            });
        }
        match self.screen {
            Screen::Rows => self.rows_input(event, pin),
            Screen::Record => self.record_input(event),
        }
    }

    fn escape(&mut self) -> Option<Action> {
        self.status.clear();
        match self.screen {
            Screen::Rows => {
                self.visible = false;
                return Some(Action::Closed);
            }
            Screen::Record => {
                if !self.record_unsaved() {
                    self.edit = None;
                }
            }
        }
        self.screen = Screen::Rows;
        None
    }

    fn rows_input(&mut self, event: &Event, pin: Option<&ModelPin>) -> Option<Action> {
        let row = self.row()?;
        if let Event::Key(key) = event {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::F(5) => return self.reread(row),
                KeyCode::F(6) => return self.more_memories(),
                KeyCode::Char('s') if ctrl => {
                    return self.write_allowed().then(|| self.save_settings()).flatten()
                }
                KeyCode::Char('d') if ctrl => {
                    self.reset_settings();
                    self.clamp();
                    self.status = "Settings edits discarded.".into();
                    return None;
                }
                KeyCode::Up | KeyCode::BackTab => {
                    self.select(-1);
                    return None;
                }
                KeyCode::Down | KeyCode::Tab => {
                    self.select(1);
                    return None;
                }
                _ => {}
            }
        }
        match row {
            Row::Mode => {
                if matches!(event, Event::Key(key) if key.code == KeyCode::Char(' ')) {
                    self.mode = if self.mode.enabled() {
                        MemoryLayers::OFF
                    } else {
                        let saved = self.saved_mode();
                        if saved.enabled() {
                            saved
                        } else {
                            MemoryLayers::FOLDER
                        }
                    };
                    self.clamp();
                } else if let Some(step) = choice(event) {
                    let at = MODES
                        .iter()
                        .position(|mode| *mode == self.mode)
                        .unwrap_or(0);
                    self.mode =
                        MODES[(at as isize + step).rem_euclid(MODES.len() as isize) as usize];
                    self.clamp();
                }
            }
            Row::AgentModel => {
                if let Some(step) = choice(event) {
                    let choices = self.agent_choices(pin);
                    let at = choices
                        .iter()
                        .position(|c| *c == self.agent_model)
                        .unwrap_or(0);
                    let next = (at as isize + step).rem_euclid(choices.len() as isize);
                    self.agent_model = choices[next as usize].clone();
                }
            }
            Row::Search => {
                if enter(event) {
                    return self.refresh(self.query.text().to_owned(), None);
                }
                type_into(&mut self.query, event, None, 256, |_| true);
            }
            Row::Memory(index) => return self.memory_key(index, event),
            Row::Draft => {
                if enter(event) {
                    self.screen = Screen::Record;
                    self.status = "This memory is absent from the current results. Your draft was kept; Ctrl+S tries to save, Ctrl+D discards edits.".into();
                }
            }
            Row::More => {
                if enter(event) {
                    return self.more_memories();
                }
            }
        }
        None
    }

    fn select(&mut self, step: isize) {
        self.status.clear();
        let last = self.rows().len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(step).min(last);
    }
    /// F5 reads what the row shows again; first it checks a write that was not confirmed.
    fn reread(&mut self, row: Row) -> Option<Action> {
        if let Some(sent) = self.lost.clone() {
            return Some(Action::Request(Operation::Check(sent)));
        }
        if matches!(row, Row::Mode | Row::AgentModel) {
            if self.settings_dirty() || self.content_unsaved() {
                self.status =
                    "Save or discard your edits (Ctrl+D) before the saved settings are read."
                        .into();
                return None;
            }
            return Some(Action::Request(Operation::Load {
                query: self.shown_query.clone(),
            }));
        }
        let query = if row == Row::Search {
            self.query.text().to_owned()
        } else {
            self.shown_query.clone()
        };
        self.refresh(query, None)
    }
    fn refresh(&mut self, query: String, after: Option<String>) -> Option<Action> {
        Some(Action::Request(Operation::Refresh(Read {
            mode: self.saved_mode(),
            query,
            after,
        })))
    }
    fn more_memories(&mut self) -> Option<Action> {
        let after = self.next_after.clone()?;
        self.refresh(self.shown_query.clone(), Some(after))
    }
    fn memory_key(&mut self, index: usize, event: &Event) -> Option<Action> {
        let Event::Key(key) = event else {
            return None;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return None;
        }
        match key.code {
            KeyCode::Char('p') => {
                return self
                    .write_allowed()
                    .then(|| self.toggle_pin(index))
                    .flatten()
            }
            KeyCode::Char('d') => {
                if self.write_allowed() {
                    self.ask_to_delete(index);
                }
            }
            KeyCode::Char('e') | KeyCode::Enter => self.open_record(index),
            _ => {}
        }
        None
    }
    fn open_record(&mut self, index: usize) {
        let Some(memory) = self.records.get(index) else {
            return;
        };
        match &self.edit {
            Some(edit) if edit.base.id == memory.id => {}
            Some(edit) if edit.dirty() => {
                self.status = "Save or discard the memory you are editing first.".into();
                return;
            }
            _ => self.edit = Some(RecordEdit::new(memory.clone())),
        }
        self.screen = Screen::Record;
    }

    fn record_input(&mut self, event: &Event) -> Option<Action> {
        if let Event::Key(key) = event {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::F(5) => return self.refresh(self.shown_query.clone(), None),
                KeyCode::Char('s') if ctrl => {
                    return self.write_allowed().then(|| self.save_record()).flatten()
                }
                _ => {}
            }
        }
        let Some(edit) = self.edit.as_mut() else {
            self.screen = Screen::Rows;
            return None;
        };
        // Only the text field has several lines; Up, Down and Enter move between the others.
        let (field, last) = (edit.selected, RecordEdit::FIELDS - 1);
        let text = field == 4;
        let columns = text.then_some(self.editor_columns.get());
        if let Event::Key(key) = event {
            match key.code {
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    edit.discard();
                    self.status = "Edits to this memory discarded.".into();
                    return None;
                }
                KeyCode::Tab => edit.selected = (field + 1).min(last),
                KeyCode::BackTab => edit.selected = field.saturating_sub(1),
                KeyCode::Enter | KeyCode::Down if !text => edit.selected = (field + 1).min(last),
                KeyCode::Up if !text => edit.selected = field.saturating_sub(1),
                KeyCode::Left | KeyCode::Right if field == 2 => {
                    let at = KINDS
                        .iter()
                        .position(|kind| *kind == edit.kind)
                        .unwrap_or(0);
                    let step = if key.code == KeyCode::Left {
                        KINDS.len() - 1
                    } else {
                        1
                    };
                    edit.kind = KINDS[(at + step) % KINDS.len()];
                }
                _ => {
                    if let Some(editor) = edit.editor() {
                        type_into(editor, event, columns, MAX_FIELD_BYTES, |_| true);
                    }
                }
            }
            return None;
        }
        if let Some(editor) = edit.editor() {
            type_into(editor, event, columns, MAX_FIELD_BYTES, |_| true);
        }
        None
    }
}

/// Left and Right step through a choice; Enter steps forward.
fn choice(event: &Event) -> Option<isize> {
    match event {
        Event::Key(key) => match key.code {
            KeyCode::Left => Some(-1),
            KeyCode::Right | KeyCode::Enter => Some(1),
            _ => None,
        },
        _ => None,
    }
}
fn enter(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.code == KeyCode::Enter)
}

/// Types into `editor`. Text that is not `accept`ed is left out; a single line has no line breaks.
fn type_into(
    editor: &mut Editor,
    event: &Event,
    columns: Option<u16>,
    limit: usize,
    accept: fn(char) -> bool,
) {
    let multiline = columns.is_some();
    match event {
        Event::Paste(text) => {
            let text: String = if multiline {
                text.clone()
            } else {
                text.replace(['\r', '\n'], " ")
                    .chars()
                    .filter(|c| accept(*c))
                    .collect()
            };
            if editor.text().len() + text.len() <= limit {
                editor.insert(&text);
            }
        }
        Event::Key(key) => {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Char('u') if ctrl && multiline => {}
                KeyCode::Char(c) if !ctrl && !accept(c) => {}
                KeyCode::Enter if multiline && editor.text().len() < limit => editor.insert("\n"),
                KeyCode::Up | KeyCode::Down if multiline => {
                    let step = if key.code == KeyCode::Up { -1 } else { 1 };
                    editor.vertical(step, columns.unwrap());
                }
                _ => super::super::input::edit_key(editor, key, limit),
            }
        }
        _ => {}
    }
}
