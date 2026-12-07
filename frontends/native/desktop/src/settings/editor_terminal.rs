//! Editor & terminal: the terminal editor's keys, the editor and shell commands the app runs, whether
//! the agent's edits are checked and formatted, and the language servers it may use. Saves publish the
//! whole revisioned configuration, as the Agents page does.

use super::language_servers::{registration, server_state, ServerState};
use super::layout::{
    alert, card, chevron, compact_section, fact_row, field_label, input_at, input_box, labelled,
    note, outline_button, row, row_icon, row_text, run, select, switch, tall_box,
};
use super::models::retry_read;
use crate::composer::input::{InputEvent, TextInput};
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Div, Entity, Render, Subscription, Task,
    Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::projects::language::LanguageConnection;
use kanto_contracts::configuration::{
    Configuration, EditorCommand, EditorPreferences, LanguageServerChoice,
};
use kanto_contracts::lsp::KnownLspServer;
use kanto_contracts::projects::language::TrustedServerView;
use std::time::Duration;

/// Most language servers one configuration holds.
const MAX_LANGUAGES: usize = 32;
const SAVE_ERROR: &str = "Couldn't save the editor settings.";
const TRUST_ERROR: &str = "Couldn't set up the language server.";
/// How long the shell fields wait after the last key before saving.
const SHELL_SAVE_AFTER: Duration = Duration::from_millis(700);

/// The inputs for one command: the program, and its arguments one per line, or on one line split
/// at spaces for the shell.
struct CommandInputs {
    executable: Entity<TextInput>,
    arguments: Entity<TextInput>,
    one_line: bool,
}

/// One trusted language server. Its inputs hold the text until a save.
struct LanguageRow {
    id: u64,
    language: Entity<TextInput>,
    server_id: Entity<TextInput>,
    _language_changes: Subscription,
    _server_changes: Subscription,
    formatting: bool,
    diagnostics: bool,
}

/// The editor and terminal settings page.
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum EditorDialog {
    Editor,
    Language(Option<u64>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveKind {
    Form,
    Vim,
    Preset,
    Detected,
    /// The inline shell fields, saved on their own after typing stops.
    Shell,
}

pub struct EditorTerminalPage {
    session: Session,
    dialog: Option<EditorDialog>,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    choosing_editor: bool,
    /// The configuration as saved. Its revision is the one a save must name.
    saved: Option<Configuration>,
    load_failed: bool,
    reload_before_save: bool,
    busy: bool,
    message: Option<&'static str>,
    vim_mode: bool,
    code_tools: bool,
    format_after_edits: bool,
    external_editor: CommandInputs,
    shell: CommandInputs,
    /// The shell save waiting for typing to stop.
    shell_save: Option<Task<()>>,
    _shell_changes: [Subscription; 2],
    languages: Vec<LanguageRow>,
    /// The language servers the daemon can run.
    servers: Vec<TrustedServerView>,
    /// The servers the daemon knows, each with its path on the daemon's machine when installed.
    known: Vec<KnownLspServer>,
    next_row: u64,
}

impl EditorTerminalPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let external_editor = command_inputs(cx, "Program", "One argument per line", false);
        let shell = command_inputs(cx, "System default", "-l", true);
        let _shell_changes = [
            cx.subscribe(&shell.executable, shell_typed),
            cx.subscribe(&shell.arguments, shell_typed),
        ];
        Self {
            session,
            dialog: None,
            focus: cx.focus_handle(),
            focus_pending: false,
            choosing_editor: false,
            saved: None,
            load_failed: false,
            reload_before_save: false,
            busy: false,
            message: None,
            vim_mode: false,
            code_tools: false,
            format_after_edits: false,
            external_editor,
            shell,
            shell_save: None,
            _shell_changes,
            languages: Vec::new(),
            servers: Vec::new(),
            known: Vec::new(),
            next_row: 0,
        }
    }

    /// Reads the saved configuration, and shows its editor settings.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_servers(cx);
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                retry_read(|| connection.load_configuration())
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                page.load_failed = result.is_err() && page.saved.is_none();
                if let Ok(configuration) = result {
                    if page.reload_before_save && !page.busy {
                        page.rebase(configuration, cx);
                    } else {
                        page.show(configuration, cx);
                    }
                } else if page.reload_before_save {
                    page.message = Some("Couldn't load the current editor settings.");
                }
                cx.notify();
            },
        );
    }

    /// Reads which language servers the daemon can run, so each row can show its state.
    fn reload_servers(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let (trusted, known) = futures_util::join!(
                    retry_read(|| connection.trusted_language_servers()),
                    retry_read(|| connection.known_language_servers()),
                );
                Ok((trusted.ok(), known.ok()))
            },
            |page, result, cx| {
                let (trusted, known) = result.unwrap_or_default();
                page.apply_servers(trusted, known);
                cx.notify();
            },
        );
    }

    fn apply_servers(
        &mut self,
        trusted: Option<Vec<TrustedServerView>>,
        known: Option<Vec<KnownLspServer>>,
    ) {
        if let Some(trusted) = trusted {
            self.servers = trusted;
        }
        if let Some(known) = known {
            self.known = known;
        }
    }

    /// Shows a configuration's editor settings unless the controls hold unsaved edits. Then the edits
    /// and their original saved revision stay together.
    fn show(&mut self, configuration: Configuration, cx: &mut Context<Self>) {
        let edited = match &self.saved {
            Some(saved) => !self.matches_saved(saved, cx),
            None => false,
        };
        if !edited
            && !self.busy
            && !matches!(self.dialog, Some(EditorDialog::Language(_)))
            && self
                .saved
                .as_ref()
                .is_none_or(|saved| saved.revision <= configuration.revision)
        {
            self.show_saved(configuration, cx);
        }
    }

    /// Whether the controls still show the saved configuration's editor settings.
    fn matches_saved(&self, saved: &Configuration, cx: &Context<Self>) -> bool {
        let editor = &saved.preferences.editor;
        self.vim_mode == editor.vim_mode
            && self.code_tools == editor.code_tools
            && self.format_after_edits == editor.format_after_edits
            && read_command(&self.external_editor, cx) == editor.external_editor
            && read_command(&self.shell, cx) == editor.shell
            && self.languages.len() == editor.language_servers.len()
            && self
                .languages
                .iter()
                .zip(&editor.language_servers)
                .all(|(row, choice)| {
                    row.language.read(cx).text() == choice.language
                        && row.server_id.read(cx).text()
                            == choice.server_id.as_deref().unwrap_or("")
                        && row.formatting == choice.formatting
                        && row.diagnostics == choice.diagnostics
                })
    }

    /// Puts a configuration's editor settings into the controls, and keeps it as the saved one.
    fn show_saved(&mut self, configuration: Configuration, cx: &mut Context<Self>) {
        let editor = configuration.preferences.editor.clone();
        self.vim_mode = editor.vim_mode;
        self.code_tools = editor.code_tools;
        self.format_after_edits = editor.format_after_edits;
        set_command(&self.external_editor, editor.external_editor.as_ref(), cx);
        set_command(&self.shell, editor.shell.as_ref(), cx);
        let languages = editor
            .language_servers
            .iter()
            .map(|choice| self.language_inputs(choice, cx))
            .collect();
        self.languages = languages;
        self.saved = Some(configuration);
    }

    fn language_inputs(
        &mut self,
        choice: &LanguageServerChoice,
        cx: &mut Context<Self>,
    ) -> LanguageRow {
        let id = self.next_row;
        self.next_row += 1;
        let language =
            cx.new(|cx| TextInput::new(cx, "Language", false, false).faint_placeholder());
        let server_id = cx.new(|cx| TextInput::new(cx, "Server", false, false).faint_placeholder());
        let _language_changes = watch_server_input(&language, cx);
        let _server_changes = watch_server_input(&server_id, cx);
        let mut row = LanguageRow {
            id,
            language,
            server_id,
            _server_changes,
            _language_changes,
            formatting: false,
            diagnostics: false,
        };
        set_language(&mut row, choice, cx);
        row
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.reload_before_save {
            return;
        }
        let Some(mut configuration) = self.saved.clone() else {
            return;
        };
        configuration.preferences.editor = EditorPreferences {
            vim_mode: self.vim_mode,
            external_editor: read_command(&self.external_editor, cx),
            shell: read_command(&self.shell, cx),
            language_servers: self
                .languages
                .iter()
                .map(|row| read_language(row, cx))
                .collect(),
            code_tools: self.code_tools,
            format_after_edits: self.format_after_edits,
        };
        self.submit(configuration, SaveKind::Form, cx);
    }

    fn submit(&mut self, configuration: Configuration, kind: SaveKind, cx: &mut Context<Self>) {
        if !configuration.preferences.editor.valid() {
            self.busy = false;
            crate::toast::show(SAVE_ERROR, cx);
            cx.notify();
            return;
        }
        let submitted = configuration.clone();
        let commands = match kind {
            SaveKind::Form => Some([
                command_text(&self.external_editor, cx),
                command_text(&self.shell, cx),
            ]),
            SaveKind::Detected => {
                let editor = &configuration.preferences.editor;
                Some([
                    saved_command_text(editor.external_editor.as_ref(), false),
                    saved_command_text(editor.shell.as_ref(), true),
                ])
            }
            SaveKind::Vim | SaveKind::Preset | SaveKind::Shell => None,
        };
        self.busy = true;
        self.message = None;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Ok((Err(ClientError::InvalidRequest), None));
                }
                let result = connection.save_configuration(configuration).await;
                let latest = if matches!(&result, Err(ClientError::Conflict)) {
                    retry_read(|| connection.load_configuration()).await.ok()
                } else {
                    None
                };
                Ok((result, latest))
            },
            move |page, result, cx| {
                let (result, latest) = result.unwrap_or((Err(ClientError::Offline), None));
                let same_commands = commands.as_ref().is_none_or(|commands| {
                    commands[0] == command_text(&page.external_editor, cx)
                        && commands[1] == command_text(&page.shell, cx)
                });
                page.finish_save(result, latest, &submitted, kind, same_commands, cx);
            },
        );
        cx.notify();
    }

    fn finish_save(
        &mut self,
        result: Result<Configuration, ClientError>,
        latest: Option<Configuration>,
        submitted: &Configuration,
        kind: SaveKind,
        same_commands: bool,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(updated) => {
                if self.saved.as_ref().is_none_or(|saved| {
                    saved.preferences.editor.language_servers
                        != updated.preferences.editor.language_servers
                }) {
                    self.notify_editors(cx);
                }
                let editor = &updated.preferences.editor;
                match kind {
                    SaveKind::Vim => self.vim_mode = editor.vim_mode,
                    SaveKind::Preset => {
                        set_command(&self.external_editor, editor.external_editor.as_ref(), cx);
                    }
                    SaveKind::Form | SaveKind::Detected | SaveKind::Shell => {}
                }
                if matches!(kind, SaveKind::Form | SaveKind::Detected)
                    && same_commands
                    && self.matches_saved(submitted, cx)
                {
                    self.dialog = None;
                    self.show_saved(updated, cx);
                } else {
                    self.saved = Some(updated);
                }
                self.message = None;
            }
            Err(ClientError::Conflict) => {
                if let Some(latest) = latest {
                    self.rebase(latest, cx);
                    // The typed shell survives the rebase; save it over the newer revision.
                    if kind == SaveKind::Shell {
                        self.queue_shell_save(cx);
                    }
                } else {
                    self.reload_before_save = true;
                    self.message = Some("Couldn't load the current editor settings.");
                }
            }
            Err(_) => crate::toast::show(SAVE_ERROR, cx),
        }
        cx.notify();
    }

    fn rebase(&mut self, latest: Configuration, cx: &mut Context<Self>) {
        let Some(saved) = &self.saved else {
            self.show_saved(latest, cx);
            return;
        };
        if latest.revision <= saved.revision {
            self.reload_before_save = true;
            self.message = Some("Couldn't load the current editor settings.");
            return;
        }
        let before = saved.preferences.editor.clone();
        let current = &latest.preferences.editor;
        if self.vim_mode == before.vim_mode {
            self.vim_mode = current.vim_mode;
        }
        if self.code_tools == before.code_tools {
            self.code_tools = current.code_tools;
        }
        if self.format_after_edits == before.format_after_edits {
            self.format_after_edits = current.format_after_edits;
        }
        if command_text(&self.external_editor, cx)
            == saved_command_text(before.external_editor.as_ref(), false)
        {
            set_command(&self.external_editor, current.external_editor.as_ref(), cx);
        }
        if command_text(&self.shell, cx) == saved_command_text(before.shell.as_ref(), true) {
            set_command(&self.shell, current.shell.as_ref(), cx);
        }
        self.languages.retain_mut(|row| {
            let draft = read_language(row, cx);
            if !before.language_servers.contains(&draft) {
                return true;
            }
            if let Some(choice) = current
                .language_servers
                .iter()
                .find(|choice| choice.language == draft.language)
            {
                if *choice != draft {
                    set_language(row, choice, cx);
                }
                true
            } else {
                false
            }
        });
        if let Some(EditorDialog::Language(Some(id))) = self.dialog {
            if !self.languages.iter().any(|row| row.id == id) {
                self.dialog = Some(EditorDialog::Language(None));
            }
        }
        for choice in &current.language_servers {
            if !before
                .language_servers
                .iter()
                .any(|old| old.language == choice.language)
                && !self
                    .languages
                    .iter()
                    .any(|row| row.language.read(cx).text().trim() == choice.language)
            {
                let row = self.language_inputs(choice, cx);
                self.languages.push(row);
            }
        }
        self.saved = Some(latest);
        self.reload_before_save = false;
        self.message = Some(if self.dialog.is_some() {
            "Settings changed elsewhere. Review your edits before saving."
        } else {
            "Settings changed elsewhere."
        });
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.dialog = None;
            self.discard(cx);
        }
    }

    /// The shell fields changed: save them after a pause, unless they hold the saved shell again.
    fn queue_shell_save(&mut self, cx: &mut Context<Self>) {
        let unchanged = self
            .saved
            .as_ref()
            .is_none_or(|saved| read_command(&self.shell, cx) == saved.preferences.editor.shell);
        self.shell_save = (!unchanged).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHELL_SAVE_AFTER).await;
                let _ = this.update(cx, |page, cx| page.save_shell(cx));
            })
        });
    }

    /// Saves only the shell, over the saved configuration. A save already running goes first.
    fn save_shell(&mut self, cx: &mut Context<Self>) {
        if self.reload_before_save {
            return;
        }
        if self.busy {
            self.queue_shell_save(cx);
            return;
        }
        let Some(mut configuration) = self.saved.clone() else {
            return;
        };
        let shell = read_command(&self.shell, cx);
        if shell == configuration.preferences.editor.shell {
            return;
        }
        configuration.preferences.editor.shell = shell;
        self.submit(configuration, SaveKind::Shell, cx);
    }

    /// Puts the saved values back, dropping a dialog's unsaved edits. The inline shell fields
    /// keep what was typed; they save on their own.
    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.saved.clone() {
            let (executable, arguments) = command_text(&self.shell, cx);
            self.show_saved(saved, cx);
            self.shell
                .executable
                .update(cx, |input, cx| input.set_text(&executable, cx));
            self.shell
                .arguments
                .update(cx, |input, cx| input.set_text(&arguments, cx));
            self.reload(cx);
            if !self.reload_before_save {
                self.message = None;
            }
            cx.notify();
        }
    }

    fn add_language(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.reload_before_save || self.languages.len() >= MAX_LANGUAGES {
            return;
        }
        self.message = None;
        let row = self.language_inputs(
            &LanguageServerChoice {
                language: String::new(),
                server_id: None,
                formatting: false,
                diagnostics: false,
            },
            cx,
        );
        let id = row.id;
        self.languages.push(row);
        self.dialog = Some(EditorDialog::Language(Some(id)));
        self.focus_pending = true;
        cx.notify();
    }

    fn remove_language(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.busy || self.reload_before_save {
            return;
        }
        self.languages.retain(|row| row.id != id);
        self.save(cx);
        cx.notify();
    }

    fn set_code_tools(&mut self, value: bool, cx: &mut Context<Self>) {
        self.code_tools = value;
        cx.notify();
    }

    fn set_format_after_edits(&mut self, value: bool, cx: &mut Context<Self>) {
        self.format_after_edits = value;
        cx.notify();
    }

    fn set_formatting(&mut self, id: u64, value: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.languages.iter_mut().find(|row| row.id == id) {
            row.formatting = value;
        }
        cx.notify();
    }

    fn set_diagnostics(&mut self, id: u64, value: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.languages.iter_mut().find(|row| row.id == id) {
            row.diagnostics = value;
        }
        cx.notify();
    }

    /// Fills the row for the server's language with the server, registers it, turns its errors on and
    /// saves the settings. The row for that language is reused when there is one.
    fn use_detected(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy || self.reload_before_save {
            return;
        }
        let Some(server) = self.known.iter().find(|known| known.id == id).cloned() else {
            return;
        };
        let index = match self
            .languages
            .iter()
            .position(|row| row.language.read(cx).text().trim() == server.language_id)
        {
            Some(index) => index,
            None => {
                if self.languages.len() >= MAX_LANGUAGES {
                    return;
                }
                self.add_language(cx);
                self.languages.len() - 1
            }
        };
        let (row_id, language, server_id) = {
            let row = &self.languages[index];
            (row.id, row.language.clone(), row.server_id.clone())
        };
        language.update(cx, |input, cx| input.set_text(&server.language_id, cx));
        server_id.update(cx, |input, cx| input.set_text(&server.id, cx));
        self.languages[index].diagnostics = true;
        self.dialog = Some(EditorDialog::Language(Some(row_id)));
        self.register_server(row_id, true, cx);
    }

    /// The servers the daemon found installed that no one has trusted yet, each with its button.
    fn detected_servers(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.known
            .iter()
            .filter(|server| {
                matches!(
                    server_state(&server.id, &server.language_id, &self.servers, &self.known),
                    ServerState::Installed { .. }
                )
            })
            .enumerate()
            .map(|(index, server)| {
                let id = server.id.clone();
                let use_server =
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.use_detected(&id, cx));
                let label = format!("Use for {}", language_label(&server.language_id));
                let can_add = self.languages.len() < MAX_LANGUAGES
                    || self
                        .languages
                        .iter()
                        .any(|row| row.language.read(cx).text().trim() == server.language_id);
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        note(format!("{} found", server.id), theme)
                            .w_full()
                            .min_w_0(),
                    )
                    .child(
                        outline_button(("use-detected-server", index), &label, theme)
                            .when(can_add, |button| button.focus_hover().on_click(use_server))
                            .when(!can_add, |button| button.opacity(0.45).cursor_default()),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// Registers the installed server a row names, at the full path it is installed at. The user
    /// has just confirmed it here, and only an administrator can register a server.
    fn register_server(&mut self, id: u64, then_save: bool, cx: &mut Context<Self>) {
        if self.busy || self.reload_before_save {
            return;
        }
        let Some(row) = self.languages.iter().find(|row| row.id == id) else {
            return;
        };
        let server = row.server_id.read(cx).text().trim().to_owned();
        let language = row.language.read(cx).text().trim();
        let ServerState::Installed { server: known } =
            server_state(&server, language, &self.servers, &self.known)
        else {
            return;
        };
        let Some(config) = registration(&known) else {
            return;
        };
        let submitted = if then_save {
            let Some(mut submitted) = self.saved.clone() else {
                return;
            };
            let choice = read_language(row, cx);
            let editor = &mut submitted.preferences.editor;
            if let Some(previous) = editor
                .language_servers
                .iter_mut()
                .find(|previous| previous.language == choice.language)
            {
                *previous = choice;
            } else {
                editor.language_servers.push(choice);
            }
            if !editor.valid() {
                crate::toast::show(SAVE_ERROR, cx);
                cx.notify();
                return;
            }
            Some(submitted)
        } else {
            None
        };
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                if super::capture_settings_failures() {
                    return Err(String::new());
                }
                connection
                    .register_language_server(config)
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| page.finish_registration(submitted, result, cx),
        );
        cx.notify();
    }

    fn finish_registration(
        &mut self,
        submitted: Option<Configuration>,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        if result.is_ok() {
            self.notify_editors(cx);
            if let Some(submitted) = submitted {
                self.submit(submitted, SaveKind::Detected, cx);
            }
            self.reload_servers(cx);
        } else {
            crate::toast::show(TRUST_ERROR, cx);
        }
        cx.notify();
    }

    fn notify_editors(&self, cx: &mut Context<Self>) {
        cx.set_global(crate::editor::language::LanguageSettingsChanged(
            self.session.runtime_id.clone(),
        ));
    }

    fn reload_action(&self, text: &str, theme: Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(alert(text.into(), theme))
            .child(
                outline_button("editor-load-retry", "Retry", theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
            )
    }
}

impl Render for EditorTerminalPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let page = div()
            .id("editor-settings")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(32.))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.dialog.is_some() {
                    this.close_dialog(cx);
                    cx.stop_propagation();
                }
            }));
        if self.saved.is_none() {
            return page.when(self.load_failed, |page| {
                page.child(self.reload_action("Couldn't load editor settings.", theme, cx))
            });
        }
        let mut page = page;
        let vim = switch("vim", self.vim_mode, theme).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                if !this.busy && !this.reload_before_save && this.dialog.is_none() {
                    if let Some(mut configuration) = this.saved.clone() {
                        let editor = &mut configuration.preferences.editor;
                        editor.vim_mode = !editor.vim_mode;
                        this.submit(configuration, SaveKind::Vim, cx);
                    }
                }
            },
        ));
        let code_tools = switch("code-tools", self.code_tools, theme)
            .tab_index(0)
            .focus(move |style| style.border_1().border_color(theme.secondary))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.set_code_tools(!this.code_tools, cx);
            }));
        let format = switch("format-after-edits", self.format_after_edits, theme)
            .tab_index(0)
            .focus(move |style| style.border_1().border_color(theme.secondary))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.set_format_after_edits(!this.format_after_edits, cx);
            }));
        // The mock's list: one row per language, then "Add language" as the card's last row.
        let mut languages = card(theme);
        for language in &self.languages {
            let id = language.id;
            let server = language.server_id.read(cx).text().trim().to_owned();
            let name = language_label(language.language.read(cx).text().trim());
            languages = languages.child(
                row(theme, false)
                    .id(("language", id as usize))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.busy || this.reload_before_save {
                            return;
                        }
                        this.message = None;
                        this.dialog = Some(EditorDialog::Language(Some(id)));
                        this.focus_pending = true;
                        cx.notify();
                    }))
                    .child(row_icon(crate::icons::KIT_CODE, theme))
                    .child(row_text(name, server, theme))
                    .child(chevron(theme)),
            );
        }
        let can_add = self.languages.len() < MAX_LANGUAGES;
        let languages = languages.child(
            super::layout::add_row("editor-add-language", "Add language", theme)
                .when(can_add, |row| {
                    row.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add_language(cx)))
                })
                .when(!can_add, |row| row.opacity(0.45).cursor_default()),
        );
        let editor_kind = match read_command(&self.external_editor, cx)
            .as_ref()
            .map(|c| c.executable.as_str())
        {
            None => 0,
            Some("code") => 1,
            Some("zed") => 2,
            Some(_) => 3,
        };
        let editor_picker = select(
            "editor-choice",
            super::layout::CONTROL_NARROW,
            &[
                "Built-in".into(),
                "VS Code".into(),
                "Zed".into(),
                "Custom…".into(),
            ],
            Some(editor_kind),
            self.choosing_editor,
            self.busy || self.reload_before_save,
            theme,
            cx,
            |page, open, cx| {
                page.choosing_editor = open;
                cx.notify();
            },
            |page, choice, cx| {
                if page.busy || page.reload_before_save || page.dialog.is_some() {
                    return;
                }
                page.message = None;
                if choice == 3 {
                    page.dialog = Some(EditorDialog::Editor);
                    page.focus_pending = true;
                    cx.notify();
                } else {
                    let command = match choice {
                        1 => Some("code"),
                        2 => Some("zed"),
                        _ => None,
                    }
                    .map(|executable| EditorCommand {
                        executable: executable.into(),
                        arguments: vec!["--wait".into()],
                    });
                    if let Some(mut configuration) = page.saved.clone() {
                        configuration.preferences.editor.external_editor = command;
                        page.submit(configuration, SaveKind::Preset, cx);
                    }
                }
            },
        );
        page = page
            .child(compact_section(
                "Editor",
                div(),
                card(theme)
                    .child(
                        row(theme, false)
                            .child(row_icon(crate::icons::KIT_EDIT, theme))
                            .child(row_text("Editor", "", theme))
                            .child(editor_picker),
                    )
                    .child(
                        div()
                            .child(
                                row(theme, true)
                                    .child(row_icon(crate::icons::KIT_KEYBOARD, theme))
                                    .child(row_text("Vim keys", "", theme))
                                    .child(vim),
                            )
                            .children(self.message.filter(|_| self.dialog.is_none()).map(|text| {
                                if self.reload_before_save {
                                    self.reload_action(text, theme, cx)
                                } else {
                                    alert(text.into(), theme)
                                }
                                .px(px(12.))
                            })),
                    ),
                theme,
            ))
            .child(compact_section(
                "Terminal",
                div(),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("Shell", theme))
                            .child(input_box(self.shell.executable.clone(), theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(field_label("Arguments", theme))
                            .child(input_box(self.shell.arguments.clone(), theme)),
                    ),
                theme,
            ))
            .child(compact_section("Language servers", div(), languages, theme));
        if let Some(dialog) = self.dialog {
            let (title, body) = match dialog {
                EditorDialog::Editor => (
                    "External editor",
                    command_section(
                        &self.external_editor,
                        "Built-in editor when empty",
                        "Graphical editors need a wait option, like code --wait.",
                        theme,
                    ),
                ),
                EditorDialog::Language(id) => {
                    let mut body = div().flex().flex_col().gap(px(12.));
                    if let Some(row) = id.and_then(|id| self.languages.iter().find(|r| r.id == id))
                    {
                        let server = row.server_id.read(cx).text().trim().to_owned();
                        let language = row.language.read(cx).text().trim().to_owned();
                        let status = server_status(row.id, &server, &language, self, cx, theme);
                        body = body.child(language_row(row, status, cx, theme));
                    }
                    body = body
                        .children(self.detected_servers(theme, cx))
                        .child(labelled("Code tools for the agent", code_tools, theme))
                        .child(labelled("Format files after agent edits", format, theme));
                    ("Language server", body)
                }
            };
            let body = body.min_w_0().children(self.message.map(|text| {
                if self.reload_before_save {
                    self.reload_action(text, theme, cx)
                } else {
                    alert(text.into(), theme)
                }
                .mt(px(8.))
                .min_w_0()
            }));
            let footer =
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        outline_button("editor-cancel", "Cancel", theme)
                            .focus_hover()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.dialog = None;
                                this.discard(cx);
                            })),
                    )
                    .child(
                        super::layout::outline_action("editor-save", "Save", self.busy, theme)
                            .when(!self.busy, |button| {
                                button.focus_hover().on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)),
                                )
                            }),
                    );
            page = page.child(super::modal::render(
                title,
                body,
                footer,
                theme,
                window,
                cx,
                Self::close_dialog,
            ));
        }
        page
    }
}

fn read_language(row: &LanguageRow, cx: &App) -> LanguageServerChoice {
    let server_id = row.server_id.read(cx).text().trim().to_owned();
    LanguageServerChoice {
        language: row.language.read(cx).text().trim().to_owned(),
        server_id: (!server_id.is_empty()).then_some(server_id),
        formatting: row.formatting,
        diagnostics: row.diagnostics,
    }
}

fn set_language(
    row: &mut LanguageRow,
    choice: &LanguageServerChoice,
    cx: &mut Context<EditorTerminalPage>,
) {
    row.language
        .update(cx, |input, cx| input.set_text(&choice.language, cx));
    row.server_id.update(cx, |input, cx| {
        input.set_text(choice.server_id.as_deref().unwrap_or(""), cx);
    });
    row.formatting = choice.formatting;
    row.diagnostics = choice.diagnostics;
}

fn command_text(inputs: &CommandInputs, cx: &App) -> (String, String) {
    (
        inputs.executable.read(cx).text().to_owned(),
        inputs.arguments.read(cx).text().to_owned(),
    )
}

fn watch_server_input(
    input: &Entity<TextInput>,
    cx: &mut Context<EditorTerminalPage>,
) -> Subscription {
    cx.subscribe(input, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Changed) {
            cx.notify();
        }
    })
}

/// A key in a shell field: the shell saves once typing stops.
fn shell_typed(
    page: &mut EditorTerminalPage,
    _: Entity<TextInput>,
    event: &InputEvent,
    cx: &mut Context<EditorTerminalPage>,
) {
    if matches!(event, InputEvent::Changed) {
        page.queue_shell_save(cx);
    }
}

fn command_inputs(
    cx: &mut Context<EditorTerminalPage>,
    program: &'static str,
    arguments: &'static str,
    one_line: bool,
) -> CommandInputs {
    CommandInputs {
        executable: cx.new(|cx| {
            TextInput::new(cx, program, false, false)
                .faint_placeholder()
                .tab_stop()
        }),
        arguments: cx.new(|cx| {
            TextInput::new(cx, arguments, !one_line, false)
                .faint_placeholder()
                .tab_stop()
        }),
        one_line,
    }
}

fn set_command(
    inputs: &CommandInputs,
    command: Option<&EditorCommand>,
    cx: &mut Context<EditorTerminalPage>,
) {
    let (executable, arguments) = saved_command_text(command, inputs.one_line);
    inputs
        .executable
        .update(cx, |input, cx| input.set_text(&executable, cx));
    inputs
        .arguments
        .update(cx, |input, cx| input.set_text(&arguments, cx));
}

fn saved_command_text(command: Option<&EditorCommand>, one_line: bool) -> (String, String) {
    let separator = if one_line { " " } else { "\n" };
    command
        .map(|command| {
            (
                command.executable.clone(),
                command.arguments.join(separator),
            )
        })
        .unwrap_or_default()
}

/// The command the inputs hold: None when the program is empty, which means inherit. Empty argument
/// lines are left out.
fn read_command(inputs: &CommandInputs, cx: &App) -> Option<EditorCommand> {
    let executable = inputs.executable.read(cx).text().trim().to_owned();
    if executable.is_empty() {
        return None;
    }
    let text = inputs.arguments.read(cx).text();
    let arguments = if inputs.one_line {
        text.split_whitespace().map(str::to_owned).collect()
    } else {
        text.lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    };
    Some(EditorCommand {
        executable,
        arguments,
    })
}

/// A program field, then its arguments in a box below, with a note above the box.
fn command_section(
    inputs: &CommandInputs,
    help: &'static str,
    arguments_note: &'static str,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(fact_row(
            "Program",
            help,
            input_at(inputs.executable.clone(), theme, 320.),
            theme,
        ))
        .child(div().mt(px(12.)).child(note("Arguments", theme)))
        .when(!arguments_note.is_empty(), |body| {
            body.child(note(arguments_note, theme))
        })
        .child(tall_box(inputs.arguments.clone(), theme))
}

/// One trusted language server: its language and server ID, what that ID means on this computer, the
/// two proposal switches, and removal.
fn language_row(
    row: &LanguageRow,
    status: Option<Div>,
    cx: &mut Context<EditorTerminalPage>,
    theme: Theme,
) -> Div {
    let id = row.id;
    let formatting_enabled = row.formatting;
    let formatting = switch(("formatting", id as usize), formatting_enabled, theme)
        .tab_index(0)
        .focus(move |style| style.border_1().border_color(theme.secondary))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_formatting(id, !formatting_enabled, cx);
        }));
    let diagnostics_enabled = row.diagnostics;
    let diagnostics = switch(("diagnostics", id as usize), diagnostics_enabled, theme)
        .tab_index(0)
        .focus(move |style| style.border_1().border_color(theme.secondary))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_diagnostics(id, !diagnostics_enabled, cx);
        }));
    let remove = cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_language(id, cx));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .py(px(12.))
        .border_b_1()
        .border_color(theme.line)
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .child(input_box(row.language.clone(), theme).flex_1().min_w_0())
                .child(input_box(row.server_id.clone(), theme).flex_1().min_w_0()),
        )
        .children(status)
        .child(labelled("Formatting proposals", formatting, theme))
        .child(labelled("Errors and warnings", diagnostics, theme))
        .child(
            div().child(
                outline_button(("remove-language", id as usize), "Remove", theme)
                    .focus_hover()
                    .on_click(remove),
            ),
        )
}

/// A language ID as a name for a button: "rust" becomes "Rust", "typescript" "TypeScript".
fn language_label(language_id: &str) -> String {
    let known = match language_id {
        "typescript" => "TypeScript",
        "typescriptreact" => "TypeScript React",
        "javascript" => "JavaScript",
        "javascriptreact" => "JavaScript React",
        "cpp" => "C++",
        "csharp" => "C#",
        "css" => "CSS",
        "html" => "HTML",
        "json" => "JSON",
        "toml" => "TOML",
        "yaml" => "YAML",
        "php" => "PHP",
        "sql" => "SQL",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let mut chars = language_id.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The selected machine's status for this language and server. An empty ID has no status.
fn server_status(
    id: u64,
    server: &str,
    language: &str,
    page: &EditorTerminalPage,
    cx: &mut Context<EditorTerminalPage>,
    theme: Theme,
) -> Option<Div> {
    if server.is_empty() {
        return None;
    }
    let state = server_state(server, language, &page.servers, &page.known);
    let text = match &state {
        ServerState::Registered { command } => format!("Registered: {command}"),
        ServerState::Mismatch { language } => {
            format!("{server} is configured for {language} and doesn't match this row's files.")
        }
        ServerState::Installed { .. } => {
            format!("{server} is installed where Kanto runs. Trust it so the editor can use it.")
        }
        ServerState::Missing { command } => {
            format!("{command} is not installed where Kanto runs.")
        }
        ServerState::Unknown => {
            "This server isn't suggested here. An administrator can register it by its full path."
                .to_owned()
        }
    };
    let status = div()
        .flex()
        .flex_col()
        .items_start()
        .min_w_0()
        .gap(px(6.))
        .child(note(text, theme).w_full().min_w_0());
    let status = match state {
        ServerState::Installed { .. } => {
            let register =
                cx.listener(move |this, _: &ClickEvent, _, cx| this.register_server(id, false, cx));
            status.child(
                outline_button(
                    ("register-server", id as usize),
                    "Trust and register",
                    theme,
                )
                .focus_hover()
                .on_click(register),
            )
        }
        _ => status,
    };
    Some(status)
}
