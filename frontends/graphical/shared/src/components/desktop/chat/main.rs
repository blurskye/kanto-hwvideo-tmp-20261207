//! Desktop transcript shell: owns the desktop scroll container and loading
//! state. Message rendering lives in `components::shared::chat`.
use crate::features::conversations::state::ChatMessage;
use crate::features::conversations::transcript::{
    ChatLoadingState, ChatTranscript, TranscriptStyle,
};
use crate::models::AppState;
use dioxus::prelude::*;

const DESKTOP_TRANSCRIPT: TranscriptStyle = TranscriptStyle {
    scroll_class: "flex-1 overflow-y-scroll pt-7 pb-6 [scrollbar-width:none] [overscroll-behavior:contain] [&::-webkit-scrollbar]:hidden",
    column_class: "mx-auto flex w-[min(840px,calc(100%_-_40px))] flex-col gap-[18px] px-0",
    scroll_style: "",
};

#[component]
pub(crate) fn DesktopChatArea(app: Signal<AppState>, messages: Vec<ChatMessage>) -> Element {
    let chat = app.read().chat.selected_chat;
    rsx! { ChatTranscript { key: "{chat}", app, messages, style: DESKTOP_TRANSCRIPT } }
}

#[component]
pub(crate) fn DesktopChatLoadingState() -> Element {
    rsx! {
        ChatLoadingState { class: "chat-loading-state flex min-w-0 flex-1 items-start justify-center px-5 pt-7" }
    }
}
