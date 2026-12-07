//! Deliberate text insertion through the platform editor, preserving native
//! selection and Undo. The ordinary input event remains the draft writer.
use dioxus::prelude::MountedEvent;
use kanto_client::connection::ClientError;

#[derive(Debug)]
pub(crate) enum InsertError {
    Refused(ClientError),
    Unconfirmed,
}
impl From<ClientError> for InsertError {
    fn from(error: ClientError) -> Self {
        Self::Refused(error)
    }
}

/// Only the browser can check the exact DOM editor and its expected text in the
/// same operation that inserts. Dioxus 0.7.10's mounted API supplies
/// focus/geometry, not a text transaction.
pub(crate) fn supported() -> bool {
    cfg!(target_arch = "wasm32")
}

/// Shown beside the disabled Insert control on platforms without a bound target.
pub(crate) fn support_reason() -> &'static str {
    "Insert is not available on this platform yet."
}

/// The caller has focused its retained composer editor and checked its owner.
/// `dom_id` is that editor's stable DOM id. Each native receiver verifies the
/// same element again in the same turn as the insert, so the text cannot land in
/// another field. Do not write the value attribute or replace the buffer to imitate
/// an input event. `Ok` means the editor took the text; the draft's input event
/// confirms it. Only a confirmed refusal permits another insertion attempt.
pub(crate) async fn insert(
    editor: MountedEvent,
    dom_id: String,
    expected: String,
    text: String,
) -> Result<(), InsertError> {
    if text.is_empty() || text.len() > 1024 * 1024 || text.contains('\0') {
        return Err(ClientError::InvalidRequest.into());
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = dom_id;
        return insert_in_browser(&editor, &expected, &text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (editor, dom_id, expected);
        Err(ClientError::Incompatible.into())
    }
}

/// Browser builds insert only into the retained textarea. Its handle and the
/// focused element are compared in this synchronous turn, before execCommand, so
/// a field that took focus after the caller's check cannot receive the text.
#[cfg(target_arch = "wasm32")]
fn insert_in_browser(editor: &MountedEvent, expected: &str, text: &str) -> Result<(), InsertError> {
    use dioxus::web::WebEventExt;
    use wasm_bindgen::JsCast;
    let target = editor.try_as_web_event().ok_or(ClientError::StaleContext)?;
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or(ClientError::Incompatible)?;
    let focused = document.active_element().ok_or(ClientError::StaleContext)?;
    let target_node: &web_sys::Node = &target;
    if !focused.is_same_node(Some(target_node)) {
        return Err(ClientError::StaleContext.into());
    }
    let textarea = target
        .dyn_ref::<web_sys::HtmlTextAreaElement>()
        .ok_or(ClientError::StaleContext)?;
    if textarea.disabled() || textarea.read_only() || textarea.value() != expected {
        return Err(ClientError::InvalidRequest.into());
    }
    let document = document
        .dyn_into::<web_sys::HtmlDocument>()
        .map_err(|_| ClientError::Incompatible)?;
    document
        .exec_command_with_show_ui_and_value("insertText", false, text)
        .map_err(|_| InsertError::Unconfirmed)
        .and_then(|inserted| {
            inserted
                .then_some(())
                .ok_or(ClientError::InvalidRequest.into())
        })
}
