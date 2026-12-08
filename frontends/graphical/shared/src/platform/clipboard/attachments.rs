//! Clipboard file acquisition. Never replaces the editor's text paste.
use kanto_client::connection::ClientError;
/// Capture browser File handles synchronously: clipboardData is only readable
/// during the paste gesture. The existing upload reads bounded chunks later.
#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_files(
    event: &dioxus::prelude::ClipboardEvent,
) -> Result<Vec<web_sys::File>, ClientError> {
    use wasm_bindgen::JsCast;
    let event = event
        .downcast::<web_sys::Event>()
        .and_then(|event| event.dyn_ref::<web_sys::ClipboardEvent>())
        .ok_or(ClientError::Incompatible)?;
    let files = event
        .clipboard_data()
        .and_then(|clipboard| clipboard.files())
        .ok_or(ClientError::Incompatible)?;
    if files.length() > 32 {
        return Err(ClientError::InvalidRequest);
    }
    let mut remaining = 512.0 * 1024.0 * 1024.0;
    (0..files.length())
        .map(|index| {
            let file = files.get(index).ok_or(ClientError::InvalidResponse)?;
            let size = file.size();
            if !size.is_finite() || size < 0.0 || size > remaining {
                return Err(ClientError::InvalidRequest);
            }
            remaining -= size;
            Ok(file)
        })
        .collect()
}
