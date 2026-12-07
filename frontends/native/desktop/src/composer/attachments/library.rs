//! Saved files: the files in the chat's folder, offered to attach to the composer.
//! Choosing a row attaches that file and closes the dialog, as the web's list does.

use crate::theme::px;
use crate::{icons, motion, net, session::Session, theme::Theme};
use gpui::{
    div, hsla, prelude::*, rgba, ClickEvent, Context, EventEmitter, FocusHandle, Hsla, Image,
    KeyDownEvent, MouseButton, Render, ScrollHandle, SharedString, Task, Window, WindowAppearance,
};
use kanto_client::{
    attachments::AttachmentConnection, connection::ClientError, projects::ProjectConnection,
};
use kanto_contracts::attachments::{Attachment, StoredAttachment, ATTACHMENT_PAGE_ROWS};
use std::{collections::HashMap, sync::Arc, time::Duration};

const THUMBNAIL_BATCH_SIZE: usize = 16;

pub enum SavedFilesEvent {
    /// A row was chosen: attach this file to the chat.
    Attach(StoredAttachment),
    Close,
}

/// The Saved files dialog for one chat.
/// The folder a chat's files are in.
struct Folder {
    directory_id: String,
}

struct Listing {
    folder: Option<Folder>,
    rows: Vec<Attachment>,
    more: bool,
}

pub struct SavedFiles {
    session: Session,
    chat_id: Option<i64>,
    /// The chat's project, whose folder holds its files; `None` for a chat without one.
    project_id: Option<i64>,
    /// The folder the files are in. `None` while the chat has none, which means nothing is saved for it.
    folder: Option<Folder>,
    /// Thumbnails of the saved images, by file id.
    thumbnails: HashMap<String, Arc<Image>>,
    files: Vec<StoredAttachment>,
    /// Whether the folder may hold files after the last one listed.
    more: bool,
    loading: bool,
    listing_failed: bool,
    preview_cursor: usize,
    previews: Option<Task<()>>,
    refresh_pending: bool,
    focus: FocusHandle,
    close_focus: FocusHandle,
    file_focus: Vec<FocusHandle>,
    more_focus: FocusHandle,
    scroll: ScrollHandle,
    focus_pending: bool,
    _load: Option<Task<()>>,
}

impl EventEmitter<SavedFilesEvent> for SavedFiles {}

impl SavedFiles {
    fn load_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.as_ref() else {
            return;
        };
        if self.previews.is_some() {
            return;
        }
        let directory = folder.directory_id.clone();
        let mut ids = Vec::new();
        for file in &self.files[self.preview_cursor..] {
            self.preview_cursor += 1;
            if file.content_type.starts_with("image/") {
                ids.push(file.id.clone());
                if ids.len() == THUMBNAIL_BATCH_SIZE {
                    break;
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            let mut found = Vec::new();
            for id in ids {
                if let Some(image) =
                    super::thumbnail(connection.clone(), directory.clone(), id.clone()).await
                {
                    found.push((id, image));
                }
            }
            found
        });
        self.previews = Some(cx.spawn(async move |this, cx| {
            let found = request.await;
            this.update(cx, |saved, cx| {
                saved.previews = None;
                saved.thumbnails.extend(found);
                saved.load_thumbnails(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn new(
        session: Session,
        chat_id: Option<i64>,
        project_id: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut saved = Self {
            session,
            chat_id,
            project_id,
            folder: None,
            thumbnails: HashMap::new(),
            files: Vec::new(),
            more: false,
            loading: false,
            listing_failed: false,
            preview_cursor: 0,
            previews: None,
            refresh_pending: false,
            focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            file_focus: Vec::new(),
            more_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            focus_pending: true,
            _load: None,
        };
        saved.read_listing(None, cx);
        saved
    }

    pub(crate) fn refresh(&mut self, runtime: &str, cx: &mut Context<Self>) {
        if self.session.runtime_id != runtime {
            return;
        }
        if self.loading {
            self.refresh_pending = true;
        } else {
            self.read_listing(None, cx);
        }
    }

    fn listed_through(&self) -> Option<(String, String)> {
        Some((
            self.folder.as_ref()?.directory_id.clone(),
            self.files.last()?.id.clone(),
        ))
    }

    /// Read the page after the last file listed.
    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(folder), Some(last)) = (&self.folder, self.files.last()) else {
            return;
        };
        if !self.loading {
            // More is removed while the next page loads; keep focus in the dialog.
            window.focus(&self.focus);
            self.read_listing(Some((folder.directory_id.clone(), last.id.clone())), cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "escape" {
            cx.emit(SavedFilesEvent::Close);
            cx.stop_propagation();
        } else if key.key == "tab"
            && !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
        {
            let tiles = self.file_focus.len();
            let count = 1 + tiles + usize::from(self.more && !self.loading && tiles > 0);
            let current = if self.close_focus.is_focused(window) {
                Some(0)
            } else if self.more_focus.is_focused(window) {
                Some(tiles + 1)
            } else {
                self.file_focus
                    .iter()
                    .position(|handle| handle.is_focused(window))
                    .map(|index| index + 1)
            };
            let next = if key.modifiers.shift {
                current.map_or(count - 1, |index| (index + count - 1) % count)
            } else {
                current.map_or(0, |index| (index + 1) % count)
            };
            if next == 0 {
                window.focus(&self.close_focus);
            } else {
                let index = next - 1;
                window.focus(self.file_focus.get(index).unwrap_or(&self.more_focus));
                self.scroll.scroll_to_item(index);
                cx.notify();
            }
            cx.stop_propagation();
        }
    }

    fn read_listing(&mut self, mut after: Option<(String, String)>, cx: &mut Context<Self>) {
        let Some(chat_id) = self.chat_id else { return };
        self.loading = true;
        self.listing_failed = false;
        cx.notify();
        let connection = self.session.connection.clone();
        let project_id = self.project_id;
        self._load = Some(cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_secs(1);
            loop {
                let connection = connection.clone();
                let Ok(request) = this.update(cx, |saved, cx| {
                    // Refresh before retrying a failed page, even if the change came during backoff.
                    if std::mem::take(&mut saved.refresh_pending) {
                        after = None;
                        delay = Duration::from_secs(1);
                    }
                    let cursor = after.clone();
                    let through = saved.listed_through();
                    let loaded = saved.files.len();
                    net::spawn(cx, async move {
                        if let Some((directory, file)) = cursor {
                            let rows = connection.attachments_page(directory, Some(file)).await?;
                            return Ok(Listing {
                                more: rows.len() == ATTACHMENT_PAGE_ROWS as usize,
                                folder: None,
                                rows,
                            });
                        }
                        // A project chat's files are in its project's folder, as the web lists them.
                        let folder = match project_id {
                            Some(project) => connection
                                .projects()
                                .await?
                                .into_iter()
                                .find(|directory| directory.record_id == Some(project))
                                .map(|directory| Folder {
                                    directory_id: directory.id,
                                }),
                            None => {
                                connection
                                    .chat_workspace(chat_id)
                                    .await?
                                    .map(|workspace| Folder {
                                        directory_id: workspace.directory_id,
                                    })
                            }
                        };
                        let Some(folder) = folder else {
                            return Ok(Listing {
                                folder: None,
                                rows: Vec::new(),
                                more: false,
                            });
                        };
                        let through = through
                            .as_ref()
                            .filter(|(directory, _)| directory == &folder.directory_id)
                            .map(|(_, id)| id.as_str());
                        let mut rows = Vec::new();
                        let mut next = None;
                        let more = loop {
                            let page = connection
                                .attachments_page(folder.directory_id.clone(), next)
                                .await?;
                            let full = page.len() == ATTACHMENT_PAGE_ROWS as usize;
                            next = page.last().map(|row| row.file.id.clone());
                            let before_boundary =
                                next.as_deref()
                                    .zip(through)
                                    .is_some_and(|(last, boundary)| last != boundary)
                                    && !rows.iter().chain(page.iter()).any(|row: &Attachment| {
                                        Some(row.file.id.as_str()) == through
                                    })
                                    && rows.len() + page.len() < loaded;
                            rows.extend(page);
                            if !full || !before_boundary {
                                break full;
                            }
                        };
                        Ok::<_, ClientError>(Listing {
                            folder: Some(folder),
                            rows,
                            more,
                        })
                    })
                }) else {
                    return;
                };
                let result = request.await;
                let applied = this.update(cx, |saved, cx| {
                    let retry = saved.apply_listing(result, after.is_some());
                    let refresh = saved.refresh_pending;
                    if !retry {
                        saved.loading = refresh;
                        saved.load_thumbnails(cx);
                        cx.notify();
                    }
                    (retry, refresh)
                });
                match applied {
                    Ok((_, true)) => {}
                    Ok((true, false)) => {
                        cx.background_executor().timer(delay).await;
                        delay = (delay * 2).min(Duration::from_secs(30));
                    }
                    _ => return,
                }
            }
        }));
    }

    fn apply_listing(&mut self, result: Result<Listing, ClientError>, append: bool) -> bool {
        let Listing { folder, rows, more } = match result {
            Err(error) if transient_listing_error(&error) => return true,
            Err(_) => {
                self.loading = false;
                self.listing_failed = true;
                return false;
            }
            Ok(page) => page,
        };
        self.loading = false;
        self.more = more;
        if !append {
            self.folder = folder;
            self.files.clear();
            self.preview_cursor = 0;
        }
        self.files.extend(rows.into_iter().map(|row| row.file));
        false
    }
}

fn transient_listing_error(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Offline
            | ClientError::Rejected(408 | 425 | 429 | 500..=599)
            | ClientError::Refused {
                status: 408 | 425 | 429 | 500..=599,
                ..
            }
    )
}

impl Render for SavedFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        self.file_focus
            .resize_with(self.files.len(), || cx.focus_handle());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let card = div()
            .w(px(520.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .rounded(px(20.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            // A press inside the card does not reach the scrim behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .text_color(theme.text)
                            .child("Saved"),
                    )
                    .child(
                        motion::feedback(
                            div().id("saved-files-close"),
                            gpui::transparent_black(),
                            theme.hover,
                            theme.hover,
                            theme.motion,
                        )
                        .focus_outline(theme.secondary)
                        .with_focus_handle(&self.close_focus)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(px(28.))
                        .h(px(28.))
                        .rounded_full()
                        .cursor_pointer()
                        .child(icons::icon(icons::CLOSE, px(16.), theme.muted))
                        .on_click(
                            cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SavedFilesEvent::Close)),
                        ),
                    ),
            )
            .child(self.scope(theme))
            .child(self.contents(theme, cx));
        let scrim = div()
            .id("saved-files-scrim")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(
                if matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                ) {
                    hsla(0., 0., 0., 0.28)
                } else {
                    rgba(0x00000047).into()
                },
            )
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SavedFilesEvent::Close)))
            .child(motion::rise(
                "saved-files-card",
                motion::SLOW,
                card.into_any_element(),
            ));
        motion::fade("saved-files-scrim", motion::FAST, scrim)
    }
}

impl SavedFiles {
    /// The folder's scope, without exposing the path on disk.
    fn scope(&self, theme: Theme) -> impl IntoElement {
        let label = if self.project_id.is_some() {
            "Project files"
        } else {
            "Chat files"
        };
        div()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme.secondary)
            .child(label)
    }

    /// The rows, or the line that says why there are none. The wording is the web's.
    fn contents(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let status = if self.loading {
            Some(crate::motion::loading("Loading files", theme).into_any_element())
        } else if self.listing_failed {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(note("Couldn't load files.".into(), theme.muted))
                    .child(
                        div()
                            .id("saved-files-retry")
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(theme.secondary)
                            .hover(move |style| style.text_color(theme.text))
                            .child("Retry")
                            .on_click(cx.listener(|saved, _: &ClickEvent, window, cx| {
                                if saved.listed_through().is_some() {
                                    saved.load_more(window, cx);
                                } else {
                                    saved.read_listing(None, cx);
                                }
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        if self.folder.is_none() && status.is_some() {
            return div().children(status).into_any_element();
        }
        if self.folder.is_none() {
            return note(
                "Files you create or attach here are saved with this chat.".to_owned(),
                theme.muted,
            )
            .into_any_element();
        }
        if self.files.is_empty() {
            return note("No saved files here".to_owned(), theme.muted).into_any_element();
        }
        // The web's saved gallery: a grid of the same cards the composer shows.
        let mut list = div()
            .id("saved-files-list")
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(
                self.files
                    .iter()
                    .zip(&self.file_focus)
                    .map(|(file, focus)| {
                        file_tile(
                            file,
                            self.thumbnails.get(&file.id).cloned(),
                            focus,
                            theme,
                            cx,
                        )
                    }),
            );
        if self.more && !self.loading && !self.listing_failed {
            list = list.child(
                motion::feedback(
                    div().id("saved-files-more"),
                    gpui::transparent_black(),
                    theme.hover,
                    theme.hover,
                    theme.motion,
                )
                .focus_outline(theme.secondary)
                .with_focus_handle(&self.more_focus)
                .flex()
                .items_center()
                .justify_center()
                .h(px(32.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(theme.secondary)
                .child("More")
                .on_click(cx.listener(|saved, _: &ClickEvent, window, cx| {
                    saved.load_more(window, cx);
                })),
            );
        }
        div().child(list).children(status).into_any_element()
    }
}

fn note(text: String, color: Hsla) -> gpui::Div {
    div()
        .py(px(12.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(color)
        .child(text)
}

/// One saved file: its name and size. Choosing it attaches it.
/// A saved file as a card, chosen to attach it to the chat.
fn file_tile(
    file: &StoredAttachment,
    thumbnail: Option<Arc<Image>>,
    focus: &FocusHandle,
    theme: Theme,
    cx: &mut Context<SavedFiles>,
) -> impl IntoElement {
    let attach = file.clone();
    motion::feedback(
        div().id(SharedString::from(format!("saved-file-{}", file.id))),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .focus_outline(theme.secondary)
    .with_focus_handle(focus)
    .cursor_pointer()
    .child(super::tile(
        &file.name,
        file.size,
        &file.content_type,
        thumbnail,
        None,
        theme,
    ))
    .on_click(
        cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.emit(SavedFilesEvent::Attach(attach.clone()))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use kanto_client::http::HttpConnection;

    #[gpui::test]
    fn failed_reads_keep_rows_and_cursor_until_the_same_read_succeeds(cx: &mut TestAppContext) {
        let session = Session {
            machine: None,
            connection: HttpConnection::new("http://localhost:9", "test")
                .unwrap()
                .into(),
            runtime_id: "test".into(),
        };
        let saved = cx.new(|cx| SavedFiles::new(session, None, None, cx));
        let row = Attachment {
            file: StoredAttachment {
                id: "old".into(),
                name: "Notes".into(),
                content_type: "text/plain".into(),
                size: 1,
            },
            project_directory_id: "folder".into(),
            chat_id: None,
            sha256: String::new(),
            retired: false,
        };
        saved.update(cx, |saved, _| {
            for append in [false, true] {
                saved.folder = Some(Folder {
                    directory_id: "folder".into(),
                });
                saved.files = vec![row.file.clone()];
                saved.more = true;
                saved.loading = true;
                assert!(saved.apply_listing(Err(ClientError::Offline), append));
                assert_eq!(saved.files, [row.file.clone()]);
                assert!(saved.more && saved.loading);

                let mut next = row.clone();
                next.file.id = "new".into();
                assert!(!saved.apply_listing(
                    Ok(Listing {
                        folder: None,
                        rows: vec![next],
                        more: false
                    }),
                    append
                ));
                assert_eq!(saved.files.last().unwrap().id, "new");
                assert_eq!(saved.files.len(), if append { 2 } else { 1 });
                assert!(!saved.more && !saved.loading);
            }
        });
    }
}
