//! Frontend-selected byte custody. Preview resources and readers are local to
//! the choosing window; only bounded byte chunks cross the daemon connection.
use super::*;
use std::{future::Future, pin::Pin, rc::Rc};

type ReadChunk = Pin<Box<dyn Future<Output = Result<Vec<u8>, ClientError>>>>;
pub(crate) struct Selection {
    pub file: StoredAttachment,
    pub(super) image: Option<Rc<Image>>,
    pub(super) video: Option<super::video::Local>,
    pub read: Box<dyn Fn(u64) -> ReadChunk>,
}
#[derive(PartialEq, Eq)]
pub(super) struct Image(pub String);
impl std::fmt::Display for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl Drop for Image {
    fn drop(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if self.0.starts_with("blob:") {
            let _ = web_sys::Url::revoke_object_url(&self.0);
        }
    }
}
impl Image {
    pub(super) fn data(mime: &str, bytes: &[u8]) -> Rc<Self> {
        Rc::new(Self(format!(
            "data:{mime};base64,{}",
            STANDARD.encode(bytes)
        )))
    }
}

pub(crate) fn file(
    file: FileData,
) -> Pin<Box<dyn Future<Output = Result<Option<Selection>, ClientError>>>> {
    let metadata = StoredAttachment {
        id: String::new(),
        name: file.name(),
        size: file.size(),
        content_type: file
            .content_type()
            .unwrap_or_else(|| "application/octet-stream".into()),
    };
    #[cfg(target_arch = "wasm32")]
    {
        let selected = file.inner().downcast_ref::<web_sys::File>().cloned();
        return Box::pin(async move {
            let file = selected.ok_or(ClientError::InvalidRequest)?;
            Ok(Some(browser_file(file, metadata)))
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = metadata;
        Box::pin(async { Err(ClientError::Incompatible) })
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn browser_file(file: web_sys::File, metadata: StoredAttachment) -> Selection {
    let image = if metadata.is_image() {
        web_sys::Url::create_object_url_with_blob(&file)
            .ok()
            .map(|url| Rc::new(Image(url)))
    } else {
        None
    };
    let video = metadata
        .is_video()
        .then(|| {
            web_sys::Url::create_object_url_with_blob(&file)
                .ok()
                .map(|url| super::video::Local(Rc::new(Image(url))))
        })
        .flatten();
    Selection {
        file: metadata,
        image,
        video,
        read: Box::new(move |offset| {
            let file = file.clone();
            Box::pin(async move {
                let end = offset
                    .checked_add(ATTACHMENT_CHUNK_BYTES as u64)
                    .ok_or(ClientError::InvalidRequest)?;
                let blob = file
                    .slice_with_f64_and_f64(offset as f64, end as f64)
                    .map_err(|_| ClientError::InvalidRequest)?;
                let buffer = wasm_bindgen_futures::JsFuture::from(blob.array_buffer())
                    .await
                    .map_err(|_| ClientError::InvalidRequest)?;
                Ok(web_sys::js_sys::Uint8Array::new(&buffer).to_vec())
            })
        }),
    }
}
