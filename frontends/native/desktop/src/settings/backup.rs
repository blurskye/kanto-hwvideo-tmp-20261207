//! Backup & import: a portable export of agent profiles, one bot's chats or the keyboard
//! shortcuts, and an import from a chosen file that is previewed before anything is written.
//! Sign-ins, secrets, attachments and saved items are not part of an export.

use super::layout::{
    card, chevron, field_label, footer, icon_button, note, outline_button, primary_button,
    primary_button_off, row, row_icon, row_text, run, section_title, select_with_hint, SelectMenu,
};
use super::modal::render as modal;
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme, ROW};
use gpui::{div, prelude::*, AnyElement, ClickEvent, Context, Render, SharedString, Window};
use kanto_client::{
    bots::BotConnection, connection::ClientError, data_maintenance::import_apply_refused,
};
use kanto_contracts::bots::Bot;
use kanto_contracts::data_maintenance::{
    BackupScope, ExportRequest, ImportChoice, ImportDecision, ImportPreview, ImportPreviewRequest,
    MaintenanceOutcome, PortableBackup, PortableData, MAX_BACKUP_BYTES,
};
use kanto_frontend_shared::commands::shortcut_bindings::Bindings;

const FILE_TOO_LARGE: &str = "Choose a file smaller than 8 MiB.";
/// The collision choices the import offers, as the mock's list: Replace only where the
/// collision allows it.
fn collision_choices(can_replace: bool) -> Vec<(ImportChoice, &'static str)> {
    let mut choices = vec![(ImportChoice::Skip, "Skip")];
    if can_replace {
        choices.push((ImportChoice::Replace, "Replace"));
    }
    choices.push((ImportChoice::KeepBoth, "Keep both"));
    choices
}

/// What an export covers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    AgentProfiles,
    BotChats,
    Shortcuts,
}

impl Scope {
    const ALL: [Scope; 3] = [Scope::AgentProfiles, Scope::BotChats, Scope::Shortcuts];

    fn label(self) -> &'static str {
        match self {
            Scope::AgentProfiles => "Agent profiles",
            Scope::BotChats => "Bot chats",
            Scope::Shortcuts => "Keyboard shortcuts",
        }
    }

    /// The mock's download name.
    fn filename(self) -> &'static str {
        match self {
            Scope::AgentProfiles => "kanto-agents.json",
            Scope::BotChats => "kanto-transcripts.json",
            Scope::Shortcuts => "kanto-shortcuts.json",
        }
    }
}

/// The one list open on the page or in the import dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Scope,
    ExportBot,
    ImportBot,
    Collision(usize),
}

/// Reads an export file into a preview request. A file over the limit is refused before it is
/// parsed.
fn parse_import(
    text: &str,
    destination: Option<String>,
) -> Result<ImportPreviewRequest, &'static str> {
    if text.len() > MAX_BACKUP_BYTES {
        return Err(FILE_TOO_LARGE);
    }
    let backup: PortableBackup =
        serde_json::from_str(text).map_err(|_| "This isn't a supported Kanto export.")?;
    let destination_bot_id = match &backup.data {
        PortableData::Transcripts(_) => destination.filter(|id| !id.is_empty()),
        PortableData::AgentProfiles(_) => None,
    };
    if matches!(&backup.data, PortableData::Transcripts(_)) && destination_bot_id.is_none() {
        return Err("Choose a bot to import the chats into.");
    }
    Ok(ImportPreviewRequest {
        backup,
        destination_bot_id,
    })
}

/// The file holds bot chats, so the dialog asks which bot to add them to.
fn holds_chats(text: &str) -> bool {
    serde_json::from_str::<PortableBackup>(text)
        .is_ok_and(|backup| matches!(backup.data, PortableData::Transcripts(_)))
}

enum Preview {
    Portable {
        preview: ImportPreview,
        destination: Option<String>,
    },
    Shortcuts {
        before: Bindings,
        after: Bindings,
    },
}

/// The backup and import page. Nothing is written until the person confirms a verified preview.
pub struct BackupPage {
    session: Session,
    bots: Vec<Bot>,
    /// The bots have been read at least once, so opening the page reads them again.
    bots_loaded: bool,
    scope: Scope,
    menu: Option<Menu>,
    importing: bool,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    /// The chosen file's name, and its text once it was read.
    filename: Option<String>,
    text: Option<String>,
    /// The chosen file holds bot chats.
    chats: bool,
    export_source: Option<String>,
    import_destination: Option<String>,
    file_acquisition: Option<gpui::Task<()>>,
    /// What the last export or import did, under the card.
    notice: Option<String>,
    preview: Option<Preview>,
    decisions: Vec<ImportDecision>,
    /// An import was sent but its outcome is not known. The preview is kept, so checking the
    /// outcome applies nothing new.
    unknown: bool,
    busy: bool,
}

impl BackupPage {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            bots: Vec::new(),
            bots_loaded: false,
            scope: Scope::AgentProfiles,
            menu: None,
            importing: false,
            focus: cx.focus_handle(),
            focus_pending: false,
            filename: None,
            text: None,
            chats: false,
            export_source: None,
            import_destination: None,
            file_acquisition: None,
            notice: None,
            preview: None,
            decisions: Vec::new(),
            unknown: false,
            busy: false,
        }
    }

    /// Reads the bots again each time the page opens, if they were read before.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.bots_loaded {
            self.load_bots(cx);
        }
    }

    fn load_bots(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .bots()
                    .await
                    .map_err(|_| "Couldn't load your bots.".to_owned())
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(bots) => {
                        page.bots = bots;
                        page.bots_loaded = true;
                        // A chosen bot that is no longer owned is no longer chosen.
                        let missing = |selected: &Option<String>| {
                            selected
                                .as_ref()
                                .is_some_and(|id| !page.bots.iter().any(|bot| &bot.id == id))
                        };
                        if missing(&page.export_source) {
                            page.export_source = None;
                        }
                        if missing(&page.import_destination) {
                            page.update_import_destination(None);
                        }
                    }
                    Err(error) => crate::toast::show(error, cx),
                }
                cx.notify();
            },
        );
    }

    fn set_menu(&mut self, menu: Menu, open: bool, cx: &mut Context<Self>) {
        if open {
            self.menu = Some(menu);
        } else if self.menu == Some(menu) {
            self.menu = None;
        }
        cx.notify();
    }

    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        self.scope = scope;
        self.menu = None;
        if scope == Scope::BotChats && !self.bots_loaded {
            self.load_bots(cx);
        }
        cx.notify();
    }

    fn clear_preview(&mut self) {
        self.preview = None;
        self.decisions.clear();
    }

    /// Opens the import dialog with no file chosen; the bots are read for "Add chats to".
    fn open_import(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        self.importing = true;
        self.focus_pending = true;
        self.menu = None;
        self.file_acquisition = None;
        self.filename = None;
        self.text = None;
        self.chats = false;
        self.clear_preview();
        if !self.bots_loaded {
            self.load_bots(cx);
        }
        cx.notify();
    }

    /// Closes the import dialog and drops its file. An import whose outcome is unknown keeps its
    /// preview, so "Check status" can still ask about it.
    fn close_import(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.importing = false;
        self.menu = None;
        self.file_acquisition = None;
        self.text = None;
        if !self.unknown {
            self.clear_preview();
        }
        cx.notify();
    }

    /// Takes a newly read file in place of the last one, and drops the old preview.
    fn load_file(&mut self, filename: Option<String>, text: String, chats: bool) {
        self.filename = filename;
        self.text = Some(text);
        self.chats = chats;
        self.clear_preview();
    }

    fn set_export_source(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        self.export_source = Some(id);
        cx.notify();
    }

    fn set_import_destination(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy || self.unknown || self.import_destination.as_ref() == Some(&id) {
            return;
        }
        self.update_import_destination(Some(id));
        cx.notify();
    }

    fn update_import_destination(&mut self, id: Option<String>) {
        if matches!(
            &self.preview,
            Some(Preview::Portable { destination: Some(bound), .. })
                if Some(bound) != id.as_ref()
        ) {
            self.clear_preview();
        }
        self.import_destination = id;
    }

    fn choose(&mut self, at: usize, choice: ImportChoice, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        let Some(Preview::Portable { preview, .. }) = &self.preview else {
            return;
        };
        let Some(collision) = preview.collisions.get(at) else {
            return;
        };
        if choice == ImportChoice::Replace && !collision.can_replace {
            return;
        }
        let key = collision.key.clone();
        self.decisions.retain(|decision| decision.key != key);
        self.decisions.push(ImportDecision { key, choice });
        cx.notify();
    }

    /// Exports the chosen data and offers it as a file to save.
    fn export(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        self.notice = None;
        let scope = self.scope;
        let backup = match scope {
            Scope::Shortcuts => {
                match super::shortcuts::bindings().and_then(|bindings| {
                    serde_json::to_string_pretty(&bindings).map_err(|e| e.to_string())
                }) {
                    Ok(text) => self.save_export(text, scope, cx),
                    Err(_) => crate::toast::show("Couldn't create the export.", cx),
                }
                cx.notify();
                return;
            }
            Scope::AgentProfiles => BackupScope::AgentProfiles,
            Scope::BotChats => match &self.export_source {
                Some(bot) if self.bots.iter().any(|known| &known.id == bot) => {
                    BackupScope::BotTranscripts {
                        bot_id: bot.clone(),
                    }
                }
                _ => {
                    crate::toast::show("Choose a bot first.", cx);
                    return;
                }
            },
        };
        self.busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .export_backup(ExportRequest { scope: backup })
                    .await
                    .map_err(|_| "Couldn't export.".to_owned())
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(bundle) => match serde_json::to_string_pretty(&bundle) {
                        Ok(text) => page.save_export(text, scope, cx),
                        Err(_) => crate::toast::show("Couldn't create the export.", cx),
                    },
                    Err(error) => crate::toast::show(error, cx),
                }
                cx.notify();
            },
        );
    }

    fn save_export(&mut self, text: String, scope: Scope, cx: &mut Context<Self>) {
        let directory = std::env::current_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&directory, Some(scope.filename()));
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                _ => return,
            };
            let _ = this.update(cx, |_, cx| {
                run(
                    cx,
                    async move {
                        tokio::task::spawn_blocking(move || {
                            kanto_platform::private_file::write_private(&path, text.as_bytes())
                        })
                        .await
                        .map_err(|error| error.to_string())?
                        .map_err(|error| error.to_string())
                    },
                    |page: &mut Self, result, cx| {
                        match result {
                            Ok(()) => page.notice = Some("Export downloaded.".to_owned()),
                            Err(_) => crate::toast::show("Couldn't save the export.", cx),
                        }
                        cx.notify();
                    },
                );
            });
        })
        .detach();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        let opening = crate::net::spawn(cx, async move {
            let Ok(Ok(Some(paths))) = picked.await else {
                return None;
            };
            let path = paths.into_iter().next()?;
            let filename = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            let opened =
                tokio::task::spawn_blocking(move || crate::local_file::open_regular(&path))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()));
            Some((filename, opened))
        });
        self.file_acquisition = Some(cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |page, cx| {
                page.file_acquisition = None;
                if page.busy || page.unknown || !page.importing {
                    return;
                }
                let Some((filename, opened)) = result else {
                    return;
                };
                // A newly chosen file replaces the last one at once, as the mock's file input.
                page.filename = filename.clone();
                page.text = None;
                page.chats = false;
                page.clear_preview();
                let (file, size) = match opened {
                    Ok(opened) => opened,
                    Err(_) => {
                        crate::toast::show("Couldn't read the file.", cx);
                        cx.notify();
                        return;
                    }
                };
                if size > MAX_BACKUP_BYTES as u64 {
                    crate::toast::show(FILE_TOO_LARGE, cx);
                    cx.notify();
                    return;
                }
                page.busy = true;
                cx.notify();
                run(
                    cx,
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let bytes =
                                crate::local_file::read_bounded(file, size, MAX_BACKUP_BYTES)
                                    .map_err(|error| {
                                        if error.kind() == std::io::ErrorKind::FileTooLarge {
                                            FILE_TOO_LARGE
                                        } else {
                                            "Couldn't read the file."
                                        }
                                    })?;
                            let text = String::from_utf8(bytes)
                                .map_err(|_| "This isn't a supported Kanto export.")?;
                            let chats = holds_chats(&text);
                            Ok::<_, &'static str>((text, chats))
                        })
                        .await
                        .map_err(|_| "Couldn't read the file.".to_owned())?
                        .map_err(str::to_owned)
                    },
                    move |page: &mut Self, result, cx| {
                        page.busy = false;
                        // A file read after the dialog closed is dropped.
                        if page.importing && page.filename == filename {
                            match result {
                                Ok((text, chats)) => page.load_file(filename, text, chats),
                                Err(error) => crate::toast::show(error, cx),
                            }
                        }
                        cx.notify();
                    },
                );
            });
        }));
    }

    /// Checks the chosen file and shows what importing it would do. Nothing is written.
    fn preview_import(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.unknown {
            return;
        }
        let Some(text) = self.text.clone() else {
            return;
        };
        self.notice = None;
        self.clear_preview();
        if let Ok(after) = Bindings::parse(
            &text,
            kanto_frontend_shared::commands::shortcuts::ShortcutPlatform::WindowsLinux,
        ) {
            match super::shortcuts::bindings() {
                Ok(before) => self.preview = Some(Preview::Shortcuts { before, after }),
                Err(error) => crate::toast::show(error, cx),
            }
            cx.notify();
            return;
        }
        let request = match parse_import(&text, self.import_destination.clone()) {
            Ok(request) => request,
            Err(message) => {
                crate::toast::show(message, cx);
                cx.notify();
                return;
            }
        };
        let destination = request.destination_bot_id.clone();
        self.busy = true;
        cx.notify();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .preview_import(request)
                    .await
                    .map_err(|_| "This file can't be imported. Nothing was changed.".to_owned())
            },
            move |page, result, cx| {
                page.busy = false;
                // A preview of a file or a bot that is no longer chosen is dropped.
                let current = page.text.as_deref() == Some(text.as_str())
                    && (destination.is_none() || page.import_destination == destination);
                if current {
                    match result {
                        Ok(preview) => {
                            if let Some(reason) = &preview.blocked_reason {
                                crate::toast::show(reason.clone(), cx);
                            }
                            page.preview = Some(Preview::Portable {
                                preview,
                                destination,
                            });
                        }
                        Err(error) => crate::toast::show(error, cx),
                    }
                }
                cx.notify();
            },
        );
    }

    /// Imports the previewed file. If the reply is unclear, the preview stays, so checking the
    /// outcome uses the same preview and cannot import twice.
    fn apply_import(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(preview) = &self.preview else {
            return;
        };
        let preview = match preview {
            Preview::Shortcuts { before, after } => {
                if self.unknown {
                    return;
                }
                let (before, after) = (before.clone(), after.clone());
                self.save_shortcuts(before, after, cx);
                return;
            }
            Preview::Portable { preview, .. } => preview,
        };
        if !preview.ready(&self.decisions) {
            return;
        }
        let checking = self.unknown;
        let request = preview.apply_request(&self.decisions, checking);
        self.busy = true;
        cx.notify();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { Ok(connection.apply_import(request).await) },
            move |page, result, cx| {
                page.busy = false;
                match result.unwrap_or(Err(ClientError::InvalidResponse)) {
                    Ok(result) if matches!(result.outcome, MaintenanceOutcome::Unknown) => {
                        page.unknown = true;
                        crate::toast::show(
                            "Couldn't confirm the import. Check the status before importing again.",
                            cx,
                        );
                    }
                    Ok(result) => {
                        page.notice = Some(match result.outcome {
                            MaintenanceOutcome::Applied if checking => {
                                "Checked. Nothing was imported again.".to_owned()
                            }
                            MaintenanceOutcome::Applied => format!(
                                "Imported {} chats and {} agents (off).",
                                result.new_chat_ids.len(),
                                result.imported_agent_ids.len()
                            ),
                            _ => "Nothing was imported.".to_owned(),
                        });
                        page.unknown = false;
                        page.clear_preview();
                        page.importing = false;
                        page.text = None;
                    }
                    Err(error) if !page.unknown && import_apply_refused(&error) => {
                        page.clear_preview();
                        crate::toast::show("Couldn't import. Preview again.", cx);
                    }
                    Err(_) => {
                        page.unknown = true;
                        crate::toast::show(
                            "Couldn't confirm the import. Check the status before importing again.",
                            cx,
                        );
                    }
                }
                cx.notify();
            },
        );
    }

    fn save_shortcuts(&mut self, before: Bindings, after: Bindings, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let save = cx
            .background_executor()
            .spawn(async move { super::shortcuts::save(before, after) });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(()) => {
                        page.clear_preview();
                        page.importing = false;
                        page.text = None;
                        page.notice = Some("Keyboard shortcuts imported.".to_owned());
                        cx.refresh_windows();
                    }
                    Err(error) if error == super::shortcuts::CHANGED => {
                        page.clear_preview();
                        crate::toast::show("Keyboard shortcuts changed. Preview again.", cx);
                    }
                    Err(error) => crate::toast::show(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn bot_names(&self) -> Vec<SharedString> {
        self.bots
            .iter()
            .map(|bot| bot.name.clone().into())
            .collect()
    }

    fn download(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        icon_button("backup-export", icons::KIT_DOWNLOAD, "Download", theme)
            .when(self.busy || self.unknown, |button| {
                button.opacity(0.5).cursor_default()
            })
            // Import ends in a chevron, so the mock lines this row's end up with its column.
            .mr(px(27.))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.export(cx)))
    }

    /// Backup, as the mock: Export with what to export and Download (a bot first for its
    /// chats), then Import.
    fn backup_section(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let blocked = self.busy || self.unknown;
        let labels: Vec<SharedString> = Scope::ALL
            .iter()
            .map(|scope| scope.label().into())
            .collect();
        let data = select_with_hint(
            "backup-scope",
            260.,
            &labels,
            Scope::ALL.iter().position(|scope| *scope == self.scope),
            self.menu == Some(Menu::Scope),
            blocked,
            "",
            None,
            SelectMenu::Control,
            theme,
            cx,
            |this: &mut Self, open, cx| this.set_menu(Menu::Scope, open, cx),
            |this: &mut Self, index, cx| {
                if let Some(scope) = Scope::ALL.get(index) {
                    this.set_scope(*scope, cx);
                }
            },
        );
        let chats = self.scope == Scope::BotChats;
        let mut export = row(theme, false)
            .child(row_icon(icons::KIT_DOWNLOAD, theme))
            .child(row_text("Export", "", theme))
            .child(data);
        if !chats {
            export = export.child(self.download(theme, cx));
        }
        let mut body = card(theme).child(export);
        if chats {
            let bots = self.bot_names();
            let chosen = self
                .bots
                .iter()
                .position(|bot| self.export_source.as_deref() == Some(bot.id.as_str()));
            let picker = select_with_hint(
                "backup-bot",
                260.,
                &bots,
                chosen,
                self.menu == Some(Menu::ExportBot),
                self.busy || !self.bots_loaded,
                "Choose a bot",
                None,
                SelectMenu::Control,
                theme,
                cx,
                |this: &mut Self, open, cx| this.set_menu(Menu::ExportBot, open, cx),
                |this: &mut Self, index, cx| {
                    if let Some(id) = this.bots.get(index).map(|bot| bot.id.clone()) {
                        this.set_export_source(id, cx);
                    }
                },
            );
            body = body.child(
                row(theme, false)
                    .child(row_icon(icons::KIT_BOT, theme))
                    .child(row_text("Bot", "", theme))
                    .child(picker)
                    .child(self.download(theme, cx)),
            );
        }
        body = body.child(
            row(theme, true)
                .id("backup-open-import")
                .when(!blocked, |row| {
                    row.cursor_pointer().hover(move |row| row.bg(theme.hover))
                })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_import(cx)))
                .child(row_icon(icons::KIT_FILE, theme))
                .child(row_text("Import", "From a Kanto export file", theme))
                .child(chevron(theme)),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(section_title("Backup", theme))
            .child(body)
            .when_some(self.notice.clone(), |section, notice| {
                section.child(note(notice, theme))
            })
    }

    /// The mock's row for an import sent without a reply: Check status asks what happened.
    fn unknown_card(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        card(theme).child(
            row(theme, true)
                .child(row_icon(icons::KIT_INFO, theme))
                .child(row_text("The last import wasn't confirmed", "", theme))
                .child(
                    outline_button("backup-check", "Check status", theme)
                        .when(self.busy, |button| button.opacity(0.5))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_import(cx))),
                ),
        )
    }

    /// The import dialog's form: File, "Add chats to" for a file of bot chats, then the preview.
    fn import_form(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let blocked = self.busy || self.unknown;
        let file = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label("File", theme))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        outline_button("backup-choose-file", "Choose file", theme)
                            .when(blocked, |button| button.opacity(0.5))
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.choose_file(cx)),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .child(self.filename.clone().unwrap_or_else(|| "None".to_owned())),
                    ),
            );
        let mut form = div().flex().flex_col().gap(px(16.)).child(file);
        if self.chats {
            let bots = self.bot_names();
            let chosen = self
                .bots
                .iter()
                .position(|bot| self.import_destination.as_deref() == Some(bot.id.as_str()));
            let picker = select_with_hint(
                "backup-import-bot",
                240.,
                &bots,
                chosen,
                self.menu == Some(Menu::ImportBot),
                self.busy || !self.bots_loaded,
                "Choose a bot",
                None,
                SelectMenu::InlinePill,
                theme,
                cx,
                |this: &mut Self, open, cx| this.set_menu(Menu::ImportBot, open, cx),
                |this: &mut Self, index, cx| {
                    if let Some(id) = this.bots.get(index).map(|bot| bot.id.clone()) {
                        this.set_import_destination(id, cx);
                    }
                },
            );
            form = form.child(picker_row(row(theme, true), "Add chats to", picker, theme));
        }
        match &self.preview {
            Some(Preview::Shortcuts { after, .. }) => {
                form = form.child(card(theme).child(row(theme, true).child(row_text(
                    "Keyboard shortcuts",
                    format!("{} custom · replaces yours", custom_count(after)),
                    theme,
                ))));
            }
            Some(Preview::Portable { preview, .. }) => {
                let count = preview.collisions.len();
                let mut list = card(theme).child(
                    row(theme, count == 0)
                        .child(row_icon(icons::KIT_CHECK, theme))
                        .child(row_text(
                            format!("{} items · {} messages", preview.items, preview.messages),
                            "",
                            theme,
                        )),
                );
                for (at, collision) in preview.collisions.iter().enumerate() {
                    let offered = collision_choices(collision.can_replace);
                    let choices: Vec<SharedString> =
                        offered.iter().map(|(_, label)| (*label).into()).collect();
                    let chosen = self
                        .decisions
                        .iter()
                        .find(|decision| decision.key == collision.key)
                        .and_then(|decision| {
                            offered
                                .iter()
                                .position(|(choice, _)| *choice == decision.choice)
                        });
                    let picker = select_with_hint(
                        "backup-collision",
                        240.,
                        &choices,
                        chosen,
                        self.menu == Some(Menu::Collision(at)),
                        blocked,
                        "Choose",
                        None,
                        SelectMenu::InlinePill,
                        theme,
                        cx,
                        move |this: &mut Self, open, cx| {
                            this.set_menu(Menu::Collision(at), open, cx)
                        },
                        move |this: &mut Self, index, cx| {
                            if let Some((choice, _)) = offered.get(index) {
                                this.choose(at, *choice, cx);
                            }
                        },
                    );
                    // Each picker sits under its own id, so their states stay apart.
                    list = list.child(div().id(("backup-collision-row", at)).child(picker_row(
                        row(theme, at + 1 == count),
                        collision.name.clone(),
                        picker,
                        theme,
                    )));
                }
                form = form.child(list);
            }
            None => {}
        }
        form.into_any_element()
    }

    /// The dialog's buttons: Cancel, then Preview, or Import once there is a preview.
    fn import_footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let free = !self.busy && !self.unknown;
        let action = match &self.preview {
            Some(preview) => {
                let ready = free
                    && match preview {
                        Preview::Portable { preview, .. } => preview.ready(&self.decisions),
                        Preview::Shortcuts { .. } => true,
                    };
                dialog_action(
                    "backup-import-apply",
                    "Import",
                    ready,
                    theme,
                    cx,
                    Self::apply_import,
                )
            }
            None => dialog_action(
                "backup-preview",
                "Preview",
                free && self.text.is_some(),
                theme,
                cx,
                Self::preview_import,
            ),
        };
        footer()
            .child(
                outline_button("backup-import-cancel", "Cancel", theme)
                    .when(self.busy, |button| button.opacity(0.5))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_import(cx))),
            )
            .child(action)
    }
}

/// A dialog's primary button, or its quiet off look while it can't act.
fn dialog_action(
    id: &'static str,
    label: &str,
    ready: bool,
    theme: Theme,
    cx: &mut Context<BackupPage>,
    act: fn(&mut BackupPage, &mut Context<BackupPage>),
) -> AnyElement {
    if ready {
        primary_button(id, label, theme)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| act(this, cx)))
            .into_any_element()
    } else {
        primary_button_off(id, label, theme).into_any_element()
    }
}

/// A dialog row whose picker opens in place: the title keeps the trigger's line while the list
/// grows the row below it.
fn picker_row(
    row: gpui::Div,
    title: impl Into<String>,
    picker: AnyElement,
    theme: Theme,
) -> gpui::Div {
    row.items_start()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(ROW))
                .flex()
                .items_center()
                .child(row_text(title, "", theme)),
        )
        .child(picker)
}

/// How many shortcuts a keymap file sets.
fn custom_count(bindings: &Bindings) -> usize {
    serde_json::to_value(bindings)
        .ok()
        .and_then(|value| value.as_object().map(|map| map.len()))
        .unwrap_or(0)
}

impl Render for BackupPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let mut page = div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(24.))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.menu.take().is_some() {
                    cx.notify();
                } else if this.importing && !this.busy {
                    this.close_import(cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }));
        if self.unknown {
            page = page.child(self.unknown_card(theme, cx));
        }
        page = page.child(self.backup_section(theme, cx));
        if self.importing {
            let body = self.import_form(theme, cx);
            let buttons = self.import_footer(theme, cx);
            page = page.child(modal(
                "Import",
                body,
                buttons,
                theme,
                window,
                cx,
                |this, cx| this.close_import(cx),
            ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    const AGENTS_EXPORT: &str = r#"{"format_version":1,"exported_at":1,"data":{"agent_profiles":[]},"sha256":"not-real","exclusions":[]}"#;
    const CHATS_EXPORT: &str = r#"{"format_version":1,"exported_at":1,"data":{"transcripts":[]},"sha256":"not-real","exclusions":[]}"#;

    fn page(cx: &mut gpui::TestAppContext) -> gpui::Entity<BackupPage> {
        cx.update(|cx| {
            crate::toast::install(cx);
        });
        cx.new(|cx| BackupPage::new(crate::settings::tests::session(), cx))
    }

    fn portable() -> Preview {
        Preview::Portable {
            preview: ImportPreview {
                id: "preview".into(),
                revision: 1,
                expires_at: 1,
                items: 1,
                messages: 0,
                collisions: Vec::new(),
                can_apply: true,
                blocked_reason: None,
                preservation: Vec::new(),
            },
            destination: None,
        }
    }

    #[gpui::test]
    fn the_page_and_the_import_dialog_render(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::toast::install(cx);
        });
        let window = cx.add_window(|_, cx| BackupPage::new(crate::settings::tests::session(), cx));
        window
            .update(cx, |page, window, cx| {
                let theme = Theme::for_appearance(window.appearance());
                let _ = page.render(window, cx);
                page.scope = Scope::BotChats;
                page.unknown = true;
                let _ = page.render(window, cx);
                page.unknown = false;
                page.chats = true;
                page.preview = Some(portable());
                let _ = page.import_form(theme, cx);
                let _ = page.import_footer(theme, cx);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_keymap_file_previews_as_shortcuts_and_a_new_file_drops_it(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.importing = true;
            page.load_file(Some("keys.json".into()), "{\r\n}\r\n".into(), false);
            page.preview_import(cx);
            let Some(Preview::Shortcuts { after, .. }) = &page.preview else {
                panic!("the keymap should produce a shortcut preview");
            };
            assert_eq!(after, &Bindings::default());
            assert_eq!(custom_count(after), 0);
            page.load_file(Some("backup.json".into()), "not a keymap".into(), false);
            assert!(page.preview.is_none());
            page.apply_import(cx);
            assert!(!page.busy);
        });
    }

    #[gpui::test]
    fn a_chats_file_asks_for_a_bot_before_it_previews(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.importing = true;
            page.load_file(
                Some("chats.json".into()),
                CHATS_EXPORT.into(),
                holds_chats(CHATS_EXPORT),
            );
            assert!(page.chats);
            page.preview_import(cx);
            assert!(!page.busy);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Choose a bot to import the chats into.")
            );
        });
    }

    #[gpui::test]
    fn closing_keeps_only_an_unconfirmed_import(cx: &mut gpui::TestAppContext) {
        let page = page(cx);
        page.update(cx, |page, cx| {
            page.importing = true;
            page.text = Some(AGENTS_EXPORT.into());
            page.preview = Some(portable());
            page.unknown = true;
            page.close_import(cx);
            assert!(!page.importing);
            assert!(page.preview.is_some());

            page.unknown = false;
            page.importing = true;
            page.close_import(cx);
            assert!(page.preview.is_none());
            assert!(page.text.is_none());
        });
    }

    #[test]
    fn replace_is_offered_only_where_the_collision_allows_it() {
        let labels = |can_replace| {
            collision_choices(can_replace)
                .into_iter()
                .map(|(_, label)| label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(true), ["Skip", "Replace", "Keep both"]);
        assert_eq!(labels(false), ["Skip", "Keep both"]);
    }

    #[test]
    fn only_a_file_of_bot_chats_asks_for_a_bot() {
        assert!(holds_chats(CHATS_EXPORT));
        assert!(!holds_chats(AGENTS_EXPORT));
        assert!(!holds_chats("{}"));
    }

    #[test]
    fn text_that_is_not_an_export_is_refused() {
        assert_eq!(
            parse_import("not json", None).err(),
            Some("This isn't a supported Kanto export.")
        );
    }

    #[test]
    fn an_oversized_file_is_refused_before_it_is_parsed() {
        let text = "x".repeat(MAX_BACKUP_BYTES + 1);
        assert_eq!(parse_import(&text, None).err(), Some(FILE_TOO_LARGE));
    }

    #[test]
    fn credentials_in_an_export_are_refused() {
        let value = AGENTS_EXPORT.replace(
            "\"exclusions\":[]",
            "\"exclusions\":[],\"credentials\":{\"token\":\"private\"}",
        );
        assert!(parse_import(&value, None).is_err());
    }

    #[test]
    fn chats_need_a_destination_bot() {
        assert_eq!(
            parse_import(CHATS_EXPORT, None).err(),
            Some("Choose a bot to import the chats into.")
        );
    }

    #[test]
    fn chats_import_into_the_chosen_bot_and_profiles_never_do() {
        let chats = parse_import(CHATS_EXPORT, Some("bot-1".to_owned())).unwrap();
        assert_eq!(chats.destination_bot_id.as_deref(), Some("bot-1"));
        let profiles = parse_import(AGENTS_EXPORT, Some("bot-1".to_owned())).unwrap();
        assert_eq!(profiles.destination_bot_id, None);
    }
}
