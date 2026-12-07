//! The mounted composer accepts a transcript as an ordinary platform edit.
//! Native selection, Undo and input events stay with the retained textarea.
use crate::platform::input::insertion::InsertError;
use crate::{
    features::{chat_sessions, media_interaction::Dictation},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;

pub(crate) fn insert(app: Signal<AppState>, dictation: Dictation) {
    let Some(owner) = chat_sessions::active_owner(&app.peek()) else {
        return;
    };
    let Ok(text) = dictation.text_for_current_editor().map(str::to_owned) else {
        return;
    };
    // Claim before the first await, so a rapid second activation is refused here.
    if dictation.claim_insertion().is_err() {
        return;
    }
    let focus = crate::primitives::focus::current();
    let dom_id = format!("chat-message-editor-{owner}");
    spawn(async move {
        let result = async {
            if !crate::platform::input::insertion::supported() {
                return Err(InsertError::from(ClientError::Incompatible));
            }
            let editor = focus.focus_editor(&dom_id).await?;
            if !dictation.can_insert() || chat_sessions::active_owner(&app.peek()) != Some(owner) {
                return Err(InsertError::from(ClientError::StaleContext));
            }
            let expected = app.peek().chat.input.clone();
            crate::platform::input::insertion::insert(editor, dom_id, expected, text).await
        }
        .await;
        match result {
            Ok(()) => dictation.finish_insertion(),
            Err(error) => {
                let message = match error {
                    InsertError::Refused(_) => "Couldn’t add the dictation to your message.",
                    InsertError::Unconfirmed => {
                        "Check your message — the dictation may not have been added."
                    }
                };
                let shown = dictation.can_insert()
                    && chat_sessions::active_owner(&app.peek()) == Some(owner);
                dictation.finish_insertion();
                if shown {
                    crate::features::notice::show(app, message);
                }
            }
        }
    });
}
