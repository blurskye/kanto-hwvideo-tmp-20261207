//! Files attached to the composer: the chips above the editor, what each chip is
//! doing, and the upload that stores a picked file in its chat's folder. A chip
//! belongs to its chat's draft (see `chat::files`) and goes with that chat's next
//! run. The Saved files dialog is in `library.rs`.

mod library;

pub use library::{SavedFiles, SavedFilesEvent};

use super::{Composer, ComposerEvent};
use crate::theme::px;
use crate::{icons, theme::Theme};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use gpui::{
    div, img, prelude::*, AnyElement, ClickEvent, Context, Div, Image, ImageFormat, ObjectFit,
    SharedString,
};
use kanto_client::{
    attachments::{AttachmentConnection, UploadUpdate},
    connection::ClientError,
    native::NativeConnection,
    projects::ProjectConnection,
};
use kanto_contracts::{
    attachments::{Attachment, StoredAttachment, UploadStart, ATTACHMENT_CHUNK_BYTES},
    projects::PrepareChatWorkspace,
};
use std::{
    io::{Read, Seek},
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
};

/// One file in the composer strip.
#[derive(Clone)]
pub struct Chip {
    /// Unique across the chats of one view, so an upload's progress finds its chip.
    pub key: u64,
    pub name: String,
    pub size: u64,
    pub state: ChipState,
    pub content_type: String,
    /// The picked image's bytes, or the daemon's preview of a stored image.
    pub image: Option<Arc<Image>>,
    upload: Arc<UploadControl>,
}

#[derive(Clone)]
pub enum ChipState {
    /// The chat's folder is being prepared. No bytes have moved yet.
    Preparing,
    /// Bytes are moving. `total` is the size of the file.
    Uploading { done: u64, total: u64 },
    /// Stored in the chat's folder. The next run takes this id.
    Stored(String),
    /// The upload did not finish. The chip stays until it is removed, and it holds
    /// the send, as the web does.
    Failed,
    /// The file may be stored, but the reply did not confirm it.
    Unconfirmed,
}

/// Removal and the final upload request compete for the same transition.
#[derive(Default)]
pub struct UploadControl(AtomicU8);

const UPLOADING: u8 = 0;
const CANCELLED: u8 = 1;
const PUBLISHING: u8 = 2;

impl UploadControl {
    pub fn accept(&self, update: UploadUpdate) -> bool {
        match update {
            UploadUpdate::Uploading { .. } => self.0.load(Ordering::Relaxed) == UPLOADING,
            UploadUpdate::Publishing { .. } => self
                .0
                .compare_exchange(UPLOADING, PUBLISHING, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok(),
        }
    }
}

impl Chip {
    /// A picked file that is about to upload.
    pub fn uploading(key: u64, file: &PickedFile) -> Self {
        Self {
            key,
            name: file.name.clone(),
            size: file.size,
            state: ChipState::Preparing,
            content_type: file.content_type.clone(),
            image: file.image.clone(),
            upload: Arc::default(),
        }
    }

    /// A file picked from Saved files. It is stored already.
    pub fn saved(key: u64, file: StoredAttachment) -> Self {
        Self {
            key,
            name: file.name,
            size: file.size,
            state: ChipState::Stored(file.id),
            content_type: file.content_type,
            image: None,
            upload: Arc::default(),
        }
    }

    pub fn upload_control(&self) -> Arc<UploadControl> {
        self.upload.clone()
    }

    fn uploading_now(&self) -> bool {
        matches!(
            self.state,
            ChipState::Preparing | ChipState::Uploading { .. }
        )
    }

    pub(crate) fn publishing(&self) -> bool {
        self.uploading_now() && self.upload.0.load(Ordering::Relaxed) == PUBLISHING
    }

    /// Cancel a running upload before removing its chip. A commit in flight wins.
    pub fn can_remove(&self) -> bool {
        !self.uploading_now()
            || self
                .upload
                .0
                .compare_exchange(UPLOADING, CANCELLED, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }
}

/// A file the user picked. It is opened before its upload starts, so a bad path
/// fails when it is picked.
pub struct PickedFile {
    pub name: String,
    pub content_type: String,
    pub size: u64,
    pub image: Option<Arc<Image>>,
    file: std::fs::File,
}

impl PickedFile {
    fn open(path: &Path, limit: Option<u64>) -> std::io::Result<Self> {
        #[cfg(unix)]
        let opened = if limit.is_some() {
            crate::local_file::open_regular_no_follow(path)
        } else {
            crate::local_file::open_regular(path)
        };
        #[cfg(not(unix))]
        let opened = crate::local_file::open_regular(path);
        let (mut file, size) = opened?;

        if limit.is_some_and(|limit| size > limit) {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }

        let content_type = content_type(path);
        let mut image = None;
        if limit.is_none() && size <= MAX_THUMBNAIL_BYTES {
            if let Some(format) = image_format(&content_type) {
                let mut bytes = Vec::new();
                let read = (&mut file)
                    .take(MAX_THUMBNAIL_BYTES + 1)
                    .read_to_end(&mut bytes);
                file.rewind()?;
                if read.is_ok() && bytes.len() as u64 <= MAX_THUMBNAIL_BYTES {
                    image = Some(Arc::new(Image::from_bytes(format, bytes)));
                }
            }
        }
        Ok(Self {
            name: path
                .file_name()
                .ok_or(std::io::ErrorKind::InvalidData)?
                .to_string_lossy()
                .into_owned(),
            content_type,
            size,
            image,
            file,
        })
    }
}

/// Open files off the UI and network threads. Clipboard paths also have a total
/// size limit and do not follow final symlinks.
pub(crate) async fn acquire_files(
    paths: Vec<std::path::PathBuf>,
    mut limit: Option<u64>,
) -> std::io::Result<Vec<PickedFile>> {
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path| {
                let file = PickedFile::open(&path, limit)?;
                if let Some(remaining) = &mut limit {
                    *remaining -= file.size;
                }
                Ok(file)
            })
            .collect()
    })
    .await
    .map_err(std::io::Error::other)?
}

/// The type sent with a picked file, from its name, as the platform's MIME table gives
/// it. A name it does not know is sent as `application/octet-stream`, which the runtime
/// names from the file name.
fn content_type(path: &Path) -> String {
    mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_owned()
}

/// The formats a thumbnail can show, from the type a file is sent with.
fn image_format(content_type: &str) -> Option<ImageFormat> {
    match content_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// Larger images are not read for a thumbnail; their chip shows the name only.
const MAX_THUMBNAIL_BYTES: u64 = 16 * 1024 * 1024;

/// Where a chat's files are stored, and the chat they belong to. A chat in a project
/// stores them in the project's folder, as the web sends them. Otherwise the daemon
/// gives the chat a scratch folder; for a chat that has none yet (chat 0) it admits a
/// new chat, titled "Files", and returns that chat.
pub struct Folder {
    pub chat_id: i64,
    pub directory_id: String,
}

pub async fn folder(
    connection: &NativeConnection,
    chat_id: i64,
    project_id: Option<i64>,
) -> Result<Folder, ClientError> {
    if let Some(project) = project_id {
        let directory = connection
            .projects()
            .await?
            .into_iter()
            .find(|directory| directory.record_id == Some(project))
            .ok_or(ClientError::InvalidResponse)?;
        return Ok(Folder {
            chat_id,
            directory_id: directory.id,
        });
    }
    // One operation per chat, so its parallel uploads share its folder. A new chat gets
    // a fresh operation, as the web's first upload does.
    let operation_id = if chat_id > 0 {
        format!("files-{chat_id}")
    } else {
        format!("files-new-{}", unique_suffix())
    };
    let workspace = connection
        .prepare_chat_workspace(PrepareChatWorkspace {
            operation_id,
            chat_id,
        })
        .await?;
    Ok(Folder {
        chat_id: workspace.chat_id,
        directory_id: workspace.directory_id,
    })
}

fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default()
}

/// Store `file` in the chat's folder: stream its bytes in, and return the stored file.
pub async fn upload(
    connection: NativeConnection,
    chat_id: i64,
    folder: String,
    file: PickedFile,
    progress: impl FnMut(UploadUpdate) -> bool,
) -> Result<Attachment, ClientError> {
    use tokio::io::AsyncReadExt;

    let source = Arc::new(tokio::sync::Mutex::new(tokio::fs::File::from_std(
        file.file,
    )));
    connection
        .upload_attachment_stream(
            UploadStart {
                project_directory_id: folder,
                chat_id: Some(chat_id),
                name: file.name,
                content_type: file.content_type,
                size: file.size,
            },
            move |_offset| {
                let source = source.clone();
                async move {
                    let mut chunk = vec![0; ATTACHMENT_CHUNK_BYTES];
                    let count = source
                        .lock()
                        .await
                        .read(&mut chunk)
                        .await
                        .map_err(|_| ClientError::InvalidRequest)?;
                    chunk.truncate(count);
                    Ok(chunk)
                }
            },
            progress,
        )
        .await
}

/// A stored file's thumbnail: the daemon's preview of it. `None` when it has none.
pub async fn thumbnail(
    connection: NativeConnection,
    folder: String,
    id: String,
) -> Option<Arc<Image>> {
    let preview = connection
        .attachment_preview(folder, id, false)
        .await
        .ok()?;
    let bytes = STANDARD.decode(preview.png_base64?).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
}

/// The files the chips hold, as the message they are sent with lists them.
pub fn sent_files(chips: &[Chip]) -> Vec<StoredAttachment> {
    chips
        .iter()
        .filter_map(|chip| match &chip.state {
            ChipState::Stored(id) => Some(StoredAttachment {
                id: id.clone(),
                name: chip.name.clone(),
                content_type: chip.content_type.clone(),
                size: chip.size,
            }),
            _ => None,
        })
        .collect()
}

/// The chips that hold a send: a file still moving, or one whose upload failed.
pub fn blocks_send(chips: &[Chip]) -> bool {
    chips
        .iter()
        .any(|chip| !matches!(chip.state, ChipState::Stored(_)))
}

/// The stored ids of the chips, in the order they were attached.
pub fn stored_ids(chips: &[Chip]) -> Vec<String> {
    chips
        .iter()
        .filter_map(|chip| match &chip.state {
            ChipState::Stored(id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// Drop the chips a run took. Chips attached since, or still moving, stay.
pub fn remove_sent(chips: &mut Vec<Chip>, sent: &[String]) {
    chips.retain(|chip| !matches!(&chip.state, ChipState::Stored(id) if sent.contains(id)));
}

/// Whole percent of a transfer with a known, nonzero total. It stays below 100
/// until the server confirms the file.
fn percent(done: u64, total: u64) -> Option<u64> {
    (done as u128 * 100)
        .checked_div(total as u128)
        .map(|value| value.min(99) as u64)
}

impl Composer {
    /// Keep the last strip mounted while its 220ms height disclosure closes.
    pub(super) fn attachment_strip(
        &mut self,
        theme: Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = !self.state.attachments.is_empty();
        if open {
            self.visible_attachments = self.state.attachments.clone();
        }
        let height =
            self.attachment_height
                .draw(if open { 112. } else { 0. }, theme.motion, window);
        if height == 0. {
            self.visible_attachments.clear();
        }
        div()
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .child(
                div()
                    .id("composer-attachment-scroll")
                    .flex()
                    .flex_row()
                    .overflow_x_scroll()
                    .gap(px(8.))
                    .pb(px(8.))
                    .children(
                        self.visible_attachments
                            .iter()
                            .map(|chip| chip_view(chip, theme, cx)),
                    ),
            )
            .into_any_element()
    }
}

fn chip_view(chip: &Chip, theme: Theme, cx: &mut Context<Composer>) -> impl IntoElement {
    let key = chip.key;
    div()
        .id(SharedString::from(format!("attachment-chip-{key}")))
        .relative()
        .child(tile(
            &chip.name,
            chip.size,
            &chip.content_type,
            chip.image.clone(),
            Some(&chip.state),
            theme,
        ))
        .when(!chip.publishing(), |tile| {
            tile.child(
                div()
                    .id(SharedString::from(format!("attachment-remove-{key}")))
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(theme.panel)
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .child(icons::icon(icons::CLOSE, px(12.), theme.muted))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(ComposerEvent::RemoveAttachment(key))
                    })),
            )
        })
}

/// A file as the web's card: a 104px image with its thumbnail, or a 196px document card
/// with an icon, the name and the size. An upload shows a scrim, with a percentage
/// when its total is known or a mark if it failed.
pub fn tile(
    name: &str,
    size: u64,
    content_type: &str,
    image: Option<Arc<Image>>,
    state: Option<&ChipState>,
    theme: Theme,
) -> Div {
    let body = if content_type.starts_with("image/") {
        match image {
            Some(image) => div()
                .w(px(104.))
                .h_full()
                .child(img(image).size_full().object_fit(ObjectFit::Cover)),
            None => div()
                .w(px(104.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted)
                .child("Image"),
        }
    } else {
        div()
            .w(px(196.))
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .p(px(14.))
            .border_1()
            .border_color(theme.line)
            .child(icons::icon(icons::FILE, px(24.), theme.muted))
            .child(
                div()
                    .min_w_0()
                    .pr(px(16.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .max_h(px(36.))
                            .overflow_hidden()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(theme.text)
                            .child(name.to_owned()),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(px(11.))
                            .text_color(theme.muted)
                            .child(
                                kanto_frontend_shared::presentation::saved_files::size_label(size),
                            ),
                    ),
            )
    };
    let mut card = div()
        .relative()
        .flex()
        .flex_none()
        .h(px(104.))
        .overflow_hidden()
        .rounded(px(12.))
        .bg(theme.raised)
        .child(body);
    match state {
        Some(ChipState::Failed) => card = card.child(scrim().child("!")),
        Some(ChipState::Unconfirmed) => {
            card = card.child(scrim().child("Check Saved files"));
        }
        Some(ChipState::Preparing) => card = card.child(scrim()),
        Some(ChipState::Uploading { done, total }) => {
            let label = percent(*done, *total).map(|p| format!("{p}%"));
            card = card.child(scrim().children(label));
        }
        _ => {}
    }
    card
}

/// The grey film over a card that is moving or failed, with its text centred.
fn scrim() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(0x0000007a))
        .text_size(px(12.))
        .text_color(gpui::white())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn acquisition_refuses_a_directory_descriptor() {
        assert!(PickedFile::open(Path::new("."), None).is_err());
    }

    fn chip(state: ChipState) -> Chip {
        Chip {
            content_type: String::new(),
            image: None,
            key: 0,
            name: "report.pdf".into(),
            size: 2048,
            state,
            upload: Arc::default(),
        }
    }

    #[test]
    fn only_stored_files_let_a_send_go() {
        assert!(!blocks_send(&[]));
        assert!(!blocks_send(&[chip(ChipState::Stored("a".into()))]));
        assert!(blocks_send(&[chip(ChipState::Preparing)]));
        assert!(blocks_send(&[chip(ChipState::Uploading {
            done: 1,
            total: 4
        })]));
        assert!(blocks_send(&[chip(ChipState::Failed)]));
    }

    #[test]
    fn a_run_takes_only_the_stored_chips_it_sent() {
        let mut chips = vec![
            chip(ChipState::Stored("one".into())),
            chip(ChipState::Stored("two".into())),
            chip(ChipState::Preparing),
        ];
        assert_eq!(stored_ids(&chips), ["one", "two"]);
        remove_sent(&mut chips, &["one".to_owned()]);
        assert_eq!(chips.len(), 2);
        assert!(blocks_send(&chips));
    }

    #[test]
    fn progress_stays_below_done_until_the_server_confirms() {
        assert_eq!(percent(2047, 2048), Some(99));
        assert_eq!(percent(0, 10), Some(0));
    }

    #[test]
    fn an_empty_file_has_no_percentage() {
        assert_eq!(percent(0, 0), None);
    }

    #[test]
    fn picked_files_send_their_extension_type() {
        assert_eq!(content_type(Path::new("report.PDF")), "application/pdf");
        assert_eq!(content_type(Path::new("photo.jpeg")), "image/jpeg");
        assert_eq!(content_type(Path::new("notes")), "application/octet-stream");
        assert_eq!(
            content_type(Path::new("data.unknownext")),
            "application/octet-stream"
        );
    }
}
