//! Row fixtures inherit the SAME appearance/reading/typed scroll owners as Chat.
//! No synthesized Port or silent native observer. No mounted window claim.
#![cfg(test)]
use super::*;

pub(super) fn provide_row_context(app: Signal<AppState>) {
    super::provide(app);
    super::use_transcript_scroll(
        "disposable-transcript-row".into(),
        app.peek().chat.selected_chat,
        None,
    );
}
