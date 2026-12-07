//! Keys and paste for the window. Only what changes the window happens here; saves,
//! loads and screen switches come back to the root as an `Action`.
use super::rows::{Control, Row};
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// What the root has to do after a key. The window already updated its own state.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Close,
    Quit,
    /// Re-read what the open section needs.
    Reload,
    /// The left list moved to another section.
    Section(Section),
    Activate {
        id: Id,
        /// Space was pressed; a tool's row flips its switch with Space and opens its list with Enter.
        space: bool,
    },
    Choose {
        id: Id,
        value: String,
    },
    Submit {
        id: Id,
        text: String,
    },
    ListChanged {
        id: Id,
        items: Vec<ListItem>,
        cursor: usize,
    },
    CombineChanged(Option<kanto_contracts::configuration::SearchModel>),
    Confirm(Id),
}

/// What a modal key did: keep the modal open, or close it with an action.
enum Step {
    Stay(Action),
    Close(Action),
}

const FILTER_LIMIT: usize = 64;
const LINE_LIMIT: usize = 256;
const SEARCH_ID_LIMIT: usize = SearchSettings::ID_LIMIT;

// Windows long paths allow 32,767 UTF-16 code units, up to three UTF-8 bytes each.
const LOCAL_PATH_BYTES: usize = if cfg!(windows) { 3 * 32_767 } else { 4096 };

#[derive(Clone, Copy)]
enum TextLimit {
    Bytes(usize),
    Characters(usize),
}

impl TextLimit {
    fn accepts(self, current: &str, inserted: &str) -> bool {
        match self {
            Self::Bytes(limit) => current.len().saturating_add(inserted.len()) <= limit,
            Self::Characters(limit) => {
                current
                    .chars()
                    .count()
                    .saturating_add(inserted.chars().count())
                    <= limit
            }
        }
    }

    fn message(self) -> String {
        match self {
            Self::Bytes(limit) => format!("Use up to {limit} bytes."),
            Self::Characters(limit) => format!("Use up to {limit} characters."),
        }
    }
}

fn scroll_modal(scroll: &mut usize, key: KeyCode, max_scroll: usize) {
    let current = (*scroll).min(max_scroll);
    *scroll = match key {
        KeyCode::Up => current.saturating_sub(1),
        KeyCode::Down => (current + 1).min(max_scroll),
        KeyCode::PageUp => current.saturating_sub(5),
        KeyCode::PageDown => (current + 5).min(max_scroll),
        _ => return,
    };
}

fn list_limit(id: &Id) -> usize {
    match id {
        Id::Search(SearchRow::Providers) => SearchSettings::ID_LIMIT,
        Id::Search(SearchRow::Overrides) => search::OVERRIDE_TEXT_LIMIT,
        _ => LINE_LIMIT,
    }
}

fn list_change(
    id: &Id,
    items: &mut Vec<ListItem>,
    cursor: &mut usize,
    next: Vec<ListItem>,
    next_cursor: usize,
) -> Step {
    if !search::auto_save(id) {
        items.clone_from(&next);
        *cursor = next_cursor;
    }
    Step::Stay(Action::ListChanged {
        id: id.clone(),
        items: next,
        cursor: next_cursor,
    })
}

fn nearest(rows: &[Row], from: usize, direction: isize) -> Option<usize> {
    let mut index = from as isize;
    while index >= 0 && (index as usize) < rows.len() {
        if rows[index as usize].selectable() {
            return Some(index as usize);
        }
        index += direction;
    }
    None
}

impl Owner {
    pub(super) fn key(&mut self, key: &KeyEvent, access: AccessScope, max_scroll: usize) -> Action {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            return Action::Quit;
        }
        if self.modal().is_some() {
            if self.accounts_writing {
                return Action::None;
            }
            if self.config_writing()
                && matches!(self.modal(), Some(Modal::List { id, .. }) if search::auto_save(id))
            {
                if key.code == KeyCode::Esc {
                    self.set_modal(None);
                }
                return Action::None;
            }
            if key.code == KeyCode::F(5)
                && (self.accounts_unknown.is_some()
                    || self.config_request.is_some()
                    || self.tools_request.is_some()
                    || matches!(self.modal(), Some(Modal::List { id, .. }) if search::auto_save(id))
                    || matches!(
                        self.modal(),
                        Some(Modal::Text {
                            id: Id::BrowserAdd,
                            ..
                        })
                    ))
            {
                return Action::Reload;
            }
            return self.modal_key(key, max_scroll);
        }
        if self.filtering {
            return self.filter_key(key, access);
        }
        let rows = self.visible_rows(access);
        self.clamp_cursor(&rows);
        match key.code {
            KeyCode::Esc => {
                if self.filter.is_some() {
                    self.clear_filter();
                } else if self.in_rows() {
                    self.focus_sections();
                } else {
                    return Action::Close;
                }
                Action::None
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.toggle_pane();
                Action::None
            }
            KeyCode::Left => {
                if self.in_rows() {
                    if let Some(action) = self.cycle(&rows, -1) {
                        return action;
                    }
                    self.focus_sections();
                }
                Action::None
            }
            KeyCode::Right => {
                if !self.in_rows() {
                    self.focus_rows();
                    return Action::None;
                }
                self.cycle(&rows, 1).unwrap_or(Action::None)
            }
            KeyCode::Up | KeyCode::Char('k') => self.step(&rows, -1),
            KeyCode::Down | KeyCode::Char('j') => self.step(&rows, 1),
            KeyCode::PageUp => self.step(&rows, -5),
            KeyCode::PageDown => self.step(&rows, 5),
            KeyCode::Home => self.jump(&rows, false),
            KeyCode::End => self.jump(&rows, true),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if !self.in_rows() {
                    self.focus_rows();
                    return Action::None;
                }
                match rows.get(self.cursor) {
                    Some(row) => Action::Activate {
                        id: row.id.clone(),
                        space: key.code == KeyCode::Char(' '),
                    },
                    None => Action::None,
                }
            }
            KeyCode::Char('/') => {
                self.start_filter();
                Action::None
            }
            KeyCode::F(5) => Action::Reload,
            _ => Action::None,
        }
    }

    /// Wheel and drag-free movement: the same steps as the arrow keys.
    pub(super) fn wheel(&mut self, delta: isize, access: AccessScope) -> Action {
        let rows = self.visible_rows(access);
        self.step(&rows, delta)
    }

    fn text_limit(&self) -> TextLimit {
        let Some(Modal::Text { id, .. }) = &self.modal else {
            return TextLimit::Bytes(LINE_LIMIT);
        };
        TextLimit::Bytes(match id {
            Id::AgentField(_, AgentField::Name) => 512,
            Id::AgentField(_, AgentField::Description) => 8192,
            Id::AgentField(_, AgentField::Instructions) => 256 * 1024,
            Id::AgentField(_, AgentField::ReminderPath)
            | Id::ProgramField(ProgramField::Program) => 4096,
            Id::ImportFile | Id::ExtensionFile => LOCAL_PATH_BYTES,
            // Each argument byte can be escaped as six JSON characters.
            Id::ProgramField(ProgramField::Arguments) => 32 * (6 * 4096 + 3) + 2,
            Id::ConnectionField(key, ConnectionField::Message) => {
                if let Some(people) = self.people.as_ref().filter(|people| &people.key == key) {
                    return TextLimit::Characters(
                        people.connection.definition.draft.service.message_limit(),
                    );
                }
                LINE_LIMIT
            }
            _ => LINE_LIMIT,
        })
    }

    pub(super) fn paste(&mut self, text: &str) {
        if self.accounts_writing {
            return;
        }
        let limit = self.text_limit();
        let config_writing = self.config_writing();
        if let Some(modal) = self.modal.as_mut() {
            match modal {
                Modal::Text {
                    editor,
                    error,
                    error_scroll,
                    ..
                } => {
                    *error = if limit.accepts(editor.text(), text) {
                        editor.insert(text);
                        None
                    } else {
                        Some(limit.message())
                    };
                    *error_scroll = 0;
                }
                Modal::Custom {
                    fields,
                    cursor,
                    error,
                    error_scroll,
                    ..
                } => {
                    let text: String = text.chars().filter(|c| !c.is_control()).collect();
                    if fields[*cursor].text().len() + text.len() <= LINE_LIMIT {
                        fields[*cursor].insert(&text);
                        *error = None;
                        *error_scroll = 0;
                    }
                }
                Modal::SearchCombine {
                    fields,
                    cursor,
                    error,
                } => {
                    let editor = &mut fields[*cursor];
                    if editor.text().len() + text.len() <= SEARCH_ID_LIMIT
                        && !text.chars().any(char::is_control)
                    {
                        editor.insert(text);
                        *error = None;
                    }
                }
                Modal::List {
                    id,
                    adding: Some(editor),
                    error,
                    ..
                } if !config_writing || !search::auto_save(id) => {
                    if super::super::input::insert_bounded(editor, text, list_limit(id)) {
                        *error = None;
                    }
                }
                _ => {}
            }
        } else if self.filtering {
            if let Some(filter) = self.filter.as_mut() {
                if filter.text().len() + text.len() <= FILTER_LIMIT {
                    filter.insert(text);
                }
            }
            self.cursor = 0;
        }
    }

    /// Row at a screen position, when the cursor should go there.
    pub(super) fn focus_sections(&mut self) {
        self.pane = Pane::Sections;
    }
    pub(super) fn focus_rows(&mut self) {
        self.pane = Pane::Rows;
    }
    fn toggle_pane(&mut self) {
        self.pane = match self.pane {
            Pane::Sections => Pane::Rows,
            Pane::Rows => Pane::Sections,
        };
    }
    pub(super) fn set_cursor(&mut self, index: usize) {
        self.cursor = index;
    }
    pub(super) fn cursor(&self) -> usize {
        self.cursor
    }
    pub(super) fn start_filter(&mut self) {
        self.filter.get_or_insert_with(Editor::default);
        self.filtering = true;
        self.cursor = 0;
        self.focus_rows();
    }

    pub(super) fn clear_filter(&mut self) {
        self.filter = None;
        self.filtering = false;
        self.cursor = 0;
    }

    fn clamp_cursor(&mut self, rows: &[Row]) {
        if rows.is_empty() {
            self.cursor = 0;
            return;
        }
        if self.cursor >= rows.len() {
            self.cursor = rows.len() - 1;
        }
        if !rows[self.cursor].selectable() {
            self.cursor = nearest(rows, self.cursor, 1)
                .or_else(|| nearest(rows, self.cursor, -1))
                .unwrap_or(0);
        }
    }

    fn step(&mut self, rows: &[Row], delta: isize) -> Action {
        match self.pane {
            Pane::Sections => {
                let index = self.section.index() as isize;
                let last = Section::ALL.len() as isize - 1;
                let next = Section::ALL[(index + delta).clamp(0, last) as usize];
                if next == self.section.rail() {
                    return Action::None;
                }
                self.select_section(next);
                Action::Section(next)
            }
            Pane::Rows => {
                if rows.is_empty() {
                    return Action::None;
                }
                let last = rows.len() as isize - 1;
                let target = (self.cursor as isize + delta).clamp(0, last) as usize;
                let direction = if delta < 0 { -1 } else { 1 };
                if let Some(index) =
                    nearest(rows, target, direction).or_else(|| nearest(rows, target, -direction))
                {
                    self.cursor = index;
                }
                Action::None
            }
        }
    }

    fn jump(&mut self, rows: &[Row], to_end: bool) -> Action {
        match self.pane {
            Pane::Sections => {
                let next = if to_end {
                    Section::ALL[Section::ALL.len() - 1]
                } else {
                    Section::ALL[0]
                };
                if next == self.section {
                    return Action::None;
                }
                self.select_section(next);
                Action::Section(next)
            }
            Pane::Rows => {
                if rows.is_empty() {
                    return Action::None;
                }
                let found = if to_end {
                    nearest(rows, rows.len() - 1, -1)
                } else {
                    nearest(rows, 0, 1)
                };
                if let Some(index) = found {
                    self.cursor = index;
                }
                Action::None
            }
        }
    }

    /// Left and Right change a choice in place when its values are known.
    fn cycle(&mut self, rows: &[Row], direction: isize) -> Option<Action> {
        let row = rows.get(self.cursor)?;
        if row.control != Control::Choice || !row.enabled || !Owner::cyclable(&row.id) {
            return None;
        }
        let current = row.choice.as_deref()?;
        let options = self.choice_options(&row.id);
        if options.is_empty() {
            return None;
        }
        let index = options
            .iter()
            .position(|option| option.value == current)
            .unwrap_or(0) as isize;
        let next = (index + direction).rem_euclid(options.len() as isize) as usize;
        Some(Action::Choose {
            id: row.id.clone(),
            value: options[next].value.clone(),
        })
    }

    fn filter_key(&mut self, key: &KeyEvent, access: AccessScope) -> Action {
        match key.code {
            KeyCode::Esc => {
                self.clear_filter();
                Action::None
            }
            KeyCode::Enter => {
                self.filtering = false;
                Action::None
            }
            KeyCode::Up => {
                let rows = self.visible_rows(access);
                self.step(&rows, -1)
            }
            KeyCode::Down => {
                let rows = self.visible_rows(access);
                self.step(&rows, 1)
            }
            _ => {
                if let Some(filter) = self.filter.as_mut() {
                    super::super::input::edit_key(filter, key, FILTER_LIMIT);
                }
                self.cursor = 0;
                Action::None
            }
        }
    }

    /// Opens the choice list for a row, with its current value under the cursor.
    /// The full sign-in link, wrapped so it can be read and selected in the terminal.
    pub(super) fn open_link(&mut self) {
        let Some(view) = self
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.view.as_ref())
        else {
            return;
        };
        let Some(uri) = view.verification_uri.clone() else {
            return;
        };
        let mut lines = vec!["Open this link in a browser:".to_owned(), uri];
        if let Some(code) = view.user_code.clone() {
            lines.push(format!("Code: {code}"));
        }
        self.set_modal(Some(Modal::Info {
            title: "Sign-in link".into(),
            lines,
            scroll: 0,
        }));
    }

    pub(super) fn open_choice(&mut self, id: Id, title: &str, current: Option<&str>) {
        let options = self.choice_options(&id);
        if options.is_empty() {
            self.set_status(match id {
                Id::Model => "No models are available yet. Sign in to a provider first",
                _ => "Nothing to choose",
            });
            return;
        }
        let cursor = current
            .and_then(|key| options.iter().position(|option| option.value == key))
            .unwrap_or(0);
        self.set_modal(Some(Modal::Choice {
            id,
            title: title.to_owned(),
            options,
            cursor,
        }));
    }

    pub(super) fn open_text(&mut self, id: Id, title: &str, initial: &str, secret: bool) {
        let mut editor = if secret {
            Editor::secret()
        } else {
            Editor::default()
        };
        editor.set(initial);
        self.set_modal(Some(Modal::Text {
            id,
            title: title.to_owned(),
            editor,
            secret,
            error: None,
            error_scroll: 0,
        }));
    }

    pub(super) fn open_custom(&mut self, id: Id, name: &str) {
        let mut name_editor = Editor::default();
        name_editor.set(name);
        self.set_modal(Some(Modal::Custom {
            id,
            fields: [name_editor, Editor::default(), Editor::secret()],
            cursor: 0,
            error: None,
            error_scroll: 0,
        }));
    }

    pub(super) fn open_search_combine(
        &mut self,
        model: Option<&kanto_contracts::configuration::SearchModel>,
    ) {
        let mut fields = [Editor::default(), Editor::default()];
        if let Some(model) = model {
            fields[0].set(&model.provider_id);
            fields[1].set(&model.model_id);
        }
        self.set_modal(Some(Modal::SearchCombine {
            fields,
            cursor: 0,
            error: None,
        }));
    }

    pub(super) fn open_list(&mut self, id: Id, title: &str, items: Vec<String>) {
        self.open_list_items(id, title, items.into_iter().map(ListItem::Text).collect());
    }

    pub(super) fn open_list_items(&mut self, id: Id, title: &str, items: Vec<ListItem>) {
        let error = if self.config_unknown.as_ref() == Some(&id) {
            self.error_for(&id)
        } else {
            None
        };
        self.set_modal(Some(Modal::List {
            id,
            title: title.to_owned(),
            items,
            cursor: 0,
            adding: None,
            error,
            pending_edit: None,
        }));
    }

    pub(super) fn open_confirm(&mut self, id: Id, question: String) {
        self.set_modal(Some(Modal::Confirm {
            id,
            question,
            scroll: 0,
        }));
    }

    /// Shows an input error without losing the typed text.
    pub(super) fn text_error(&mut self, message: &str) {
        if let Some(
            Modal::Text {
                error,
                error_scroll,
                ..
            }
            | Modal::Custom {
                error,
                error_scroll,
                ..
            },
        ) = self.modal.as_mut()
        {
            *error = Some(message.to_owned());
            *error_scroll = 0;
        }
    }

    fn modal_key(&mut self, key: &KeyEvent, max_scroll: usize) -> Action {
        let limit = self.text_limit();
        let saving_search_list = self.config_request.is_some()
            && matches!(
                self.modal,
                Some(Modal::List {
                    id: Id::Search(SearchRow::Providers | SearchRow::Overrides),
                    ..
                })
            );
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let step = match self.modal.as_mut() {
            None => return Action::None,
            Some(Modal::Choice {
                id,
                options,
                cursor,
                ..
            }) => match key.code {
                KeyCode::Esc => Step::Close(Action::None),
                KeyCode::Enter | KeyCode::Char(' ') => match options.get(*cursor) {
                    Some(option) => Step::Close(Action::Choose {
                        id: id.clone(),
                        value: option.value.clone(),
                    }),
                    None => Step::Close(Action::None),
                },
                KeyCode::Up | KeyCode::Char('k') => {
                    *cursor = cursor.saturating_sub(1);
                    Step::Stay(Action::None)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if *cursor + 1 < options.len() {
                        *cursor += 1;
                    }
                    Step::Stay(Action::None)
                }
                KeyCode::Home => {
                    *cursor = 0;
                    Step::Stay(Action::None)
                }
                KeyCode::End => {
                    *cursor = options.len().saturating_sub(1);
                    Step::Stay(Action::None)
                }
                KeyCode::PageUp => {
                    *cursor = cursor.saturating_sub(5);
                    Step::Stay(Action::None)
                }
                KeyCode::PageDown => {
                    *cursor = (*cursor + 5).min(options.len().saturating_sub(1));
                    Step::Stay(Action::None)
                }
                _ => Step::Stay(Action::None),
            },
            Some(Modal::Text {
                id,
                editor,
                error,
                error_scroll,
                ..
            }) => match key.code {
                KeyCode::Esc => Step::Close(Action::None),
                KeyCode::Enter
                    if matches!(id, Id::AgentField(_, AgentField::Instructions))
                        && key.modifiers.contains(KeyModifiers::SHIFT) =>
                {
                    *error = if limit.accepts(editor.text(), "\n") {
                        editor.insert("\n");
                        None
                    } else {
                        Some(limit.message())
                    };
                    *error_scroll = 0;
                    Step::Stay(Action::None)
                }
                KeyCode::Enter => Step::Stay(Action::Submit {
                    id: id.clone(),
                    text: if matches!(id, Id::Credential { .. }) {
                        String::new()
                    } else {
                        editor.text().to_owned()
                    },
                }),
                KeyCode::PageUp => {
                    *error_scroll = (*error_scroll).min(max_scroll).saturating_sub(1);
                    Step::Stay(Action::None)
                }
                KeyCode::PageDown => {
                    *error_scroll = error_scroll.saturating_add(1).min(max_scroll);
                    Step::Stay(Action::None)
                }
                _ => {
                    let exceeds_limit = matches!(key.code, KeyCode::Char(ch)
                        if !key.modifiers.intersects(
                            KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER
                        ) && !limit.accepts(editor.text(), ch.encode_utf8(&mut [0; 4])));
                    *error = if exceeds_limit {
                        Some(limit.message())
                    } else {
                        super::super::input::edit_key(editor, key, usize::MAX);
                        None
                    };
                    *error_scroll = 0;
                    Step::Stay(Action::None)
                }
            },
            Some(Modal::Custom {
                id,
                fields,
                cursor,
                error,
                error_scroll,
            }) => match key.code {
                KeyCode::Esc => Step::Close(Action::None),
                KeyCode::Tab => {
                    *cursor = (*cursor + 1) % 3;
                    Step::Stay(Action::None)
                }
                KeyCode::BackTab => {
                    *cursor = (*cursor + 2) % 3;
                    Step::Stay(Action::None)
                }
                KeyCode::Enter => Step::Stay(Action::Submit {
                    id: id.clone(),
                    text: String::new(),
                }),
                KeyCode::PageUp => {
                    *error_scroll = (*error_scroll).min(max_scroll).saturating_sub(1);
                    Step::Stay(Action::None)
                }
                KeyCode::PageDown => {
                    *error_scroll = error_scroll.saturating_add(1).min(max_scroll);
                    Step::Stay(Action::None)
                }
                _ => {
                    super::super::input::edit_key(&mut fields[*cursor], key, LINE_LIMIT);
                    *error = None;
                    *error_scroll = 0;
                    Step::Stay(Action::None)
                }
            },
            Some(Modal::SearchCombine {
                fields,
                cursor,
                error,
            }) => match key.code {
                KeyCode::Esc => Step::Close(Action::None),
                KeyCode::Tab | KeyCode::BackTab => {
                    *cursor = 1 - *cursor;
                    Step::Stay(Action::None)
                }
                KeyCode::Enter => {
                    match search::combine_from_fields(fields[0].text(), fields[1].text()) {
                        Ok(model) => Step::Close(Action::CombineChanged(model)),
                        Err(message) => {
                            *error = Some(message);
                            Step::Stay(Action::None)
                        }
                    }
                }
                _ => {
                    super::super::input::edit_key(&mut fields[*cursor], key, SEARCH_ID_LIMIT);
                    *error = None;
                    Step::Stay(Action::None)
                }
            },
            Some(Modal::List {
                id,
                items,
                cursor,
                adding,
                error,
                ..
            }) => {
                let auto_save = search::auto_save(id);
                if let Some(editor) = adding.as_mut() {
                    match key.code {
                        KeyCode::Esc => {
                            *adding = None;
                            if !saving_search_list {
                                *error = None;
                            }
                            Step::Stay(Action::None)
                        }
                        _ if saving_search_list => Step::Stay(Action::None),
                        KeyCode::Enter => {
                            let text = editor.text().to_owned();
                            match super::search::check_entry(id, items, &text) {
                                Ok(entry) => {
                                    let mut next = items.clone();
                                    next.push(entry);
                                    let next_cursor = next.len() - 1;
                                    if !auto_save {
                                        *adding = None;
                                        *error = None;
                                    }
                                    list_change(id, items, cursor, next, next_cursor)
                                }
                                Err(message) => {
                                    *error = Some(message);
                                    Step::Stay(Action::None)
                                }
                            }
                        }
                        _ => {
                            super::super::input::edit_key(editor, key, list_limit(id));
                            *error = None;
                            Step::Stay(Action::None)
                        }
                    }
                } else {
                    match key.code {
                        KeyCode::Esc | KeyCode::Enter => Step::Close(Action::None),
                        KeyCode::Up
                            if ctrl
                                && *id != Id::Search(SearchRow::Overrides)
                                && !saving_search_list
                                && *cursor > 0 =>
                        {
                            let mut next = items.clone();
                            let next_cursor = *cursor - 1;
                            next.swap(*cursor, next_cursor);
                            list_change(id, items, cursor, next, next_cursor)
                        }
                        KeyCode::Down
                            if ctrl
                                && *id != Id::Search(SearchRow::Overrides)
                                && !saving_search_list
                                && *cursor + 1 < items.len() =>
                        {
                            let mut next = items.clone();
                            let next_cursor = *cursor + 1;
                            next.swap(*cursor, next_cursor);
                            list_change(id, items, cursor, next, next_cursor)
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            *cursor = cursor.saturating_sub(1);
                            Step::Stay(Action::None)
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if *cursor + 1 < items.len() {
                                *cursor += 1;
                            }
                            Step::Stay(Action::None)
                        }
                        KeyCode::Char('a') | KeyCode::Char('+') | KeyCode::Insert
                            if !saving_search_list =>
                        {
                            *adding = Some(Editor::default());
                            Step::Stay(Action::None)
                        }
                        KeyCode::Char('x') | KeyCode::Delete
                            if !saving_search_list && *cursor < items.len() =>
                        {
                            let mut next = items.clone();
                            next.remove(*cursor);
                            let next_cursor = (*cursor).min(next.len().saturating_sub(1));
                            list_change(id, items, cursor, next, next_cursor)
                        }
                        _ => Step::Stay(Action::None),
                    }
                }
            }
            Some(Modal::Info { scroll, .. }) => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char(' ') => Step::Close(Action::None),
                _ => {
                    scroll_modal(scroll, key.code, max_scroll);
                    Step::Stay(Action::None)
                }
            },
            Some(Modal::Confirm { id, scroll, .. }) => match (key.kind, key.code) {
                (KeyEventKind::Press, KeyCode::Char('y')) if key.modifiers.is_empty() => {
                    Step::Close(Action::Confirm(id.clone()))
                }
                (KeyEventKind::Press, KeyCode::Char('n') | KeyCode::Esc) => {
                    Step::Close(Action::None)
                }
                _ => {
                    scroll_modal(scroll, key.code, max_scroll);
                    Step::Stay(Action::None)
                }
            },
        };
        match step {
            Step::Stay(action) => action,
            Step::Close(action) => {
                if matches!(
                    self.modal,
                    Some(Modal::Text {
                        id: Id::MachineName,
                        ..
                    })
                ) {
                    self.machine_name_base = None;
                }
                self.modal = None;
                action
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_requires_a_fresh_yes_key() {
        let mut owner = Owner::default();
        owner.open_confirm(Id::PoolDelete, "Delete this pool?".into());
        for (code, kind) in [
            (KeyCode::Enter, KeyEventKind::Press),
            (KeyCode::Enter, KeyEventKind::Repeat),
            (KeyCode::Char('y'), KeyEventKind::Repeat),
        ] {
            let key = KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind);
            assert_eq!(owner.key(&key, AccessScope::FullAccess, 0), Action::None);
        }
        let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        assert_eq!(
            owner.key(&yes, AccessScope::FullAccess, 0),
            Action::Confirm(Id::PoolDelete)
        );
        assert!(owner.modal().is_none());
    }
}
