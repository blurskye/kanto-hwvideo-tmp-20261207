//! A new chat with a bot, before anything is sent: its face, name and what it does, then a few
//! ways to start. The first send creates the chat with the bot bound to it.
use super::*;
use kanto_contracts::bots::Bot;

/// What the mock offers under a bot's name.
const STARTERS: [&str; 3] = [
    "What can you do for me?",
    "What do you know about me?",
    "Check in with me every morning",
];

/// The line under the bot's name: its tag, else the first line of its instructions.
pub(super) fn tagline(bot: &Bot) -> String {
    bot.tag
        .as_deref()
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .or_else(|| {
            bot.instructions
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty())
        })
        .unwrap_or("Your bot")
        .to_owned()
}

impl ChatView {
    /// Shows a new chat as this bot's own chat. The first message creates it with the bot.
    pub(crate) fn start_with_bot(&mut self, bot: Bot, cx: &mut Context<Self>) {
        if self.chat_id.is_some() {
            return;
        }
        self.pending_bot = Some(bot);
        self.sync_place(cx);
        self.sync_composer(cx);
        cx.notify();
    }

    /// The bot this new chat was started with, until it is made.
    pub(crate) fn pending_bot(&self) -> Option<&Bot> {
        self.pending_bot.as_ref().filter(|_| self.chat_id.is_none())
    }

    /// The bot a chat that isn't made yet will be created with.
    pub(super) fn pending_bot_id(&self, chat_id: i64) -> Option<String> {
        (chat_id == 0)
            .then(|| self.pending_bot.as_ref().map(|bot| bot.id.clone()))
            .flatten()
    }

    /// The bot's intro, in place of the empty chat's question.
    pub(super) fn bot_intro(&self, bot: &Bot, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let starters = STARTERS.iter().enumerate().map(|(index, text)| {
            crate::motion::feedback(
                div()
                    .id(("bot-intro-starter", index))
                    .h(px(36.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .rounded(px(999.))
                    .border_1()
                    .border_color(theme.line)
                    .text_size(px(13.))
                    .cursor_pointer(),
                theme.raised,
                theme.hover,
                theme.hover,
                theme.motion,
            )
            .foreground(theme.secondary, theme.text, theme.text)
            .focus_outline(theme.text)
            .child(*text)
            .on_click(cx.listener(move |chat, _: &ClickEvent, window, cx| {
                chat.composer
                    .update(cx, |composer, cx| composer.set_text(text, cx));
                chat.focus_composer(window, cx);
            }))
        });
        div()
            .debug_selector(|| "chat-bot-intro".into())
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .child(div().mb(px(6.)).child(crate::avatar::avatar(
                "bot-intro-face",
                crate::avatar::Look::of(bot),
                64.,
                theme,
            )))
            .child(
                div()
                    .text_size(px(22.))
                    .line_height(px(28.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(bot.name.clone()),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(theme.muted)
                    .text_center()
                    .child(tagline(bot)),
            )
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.))
                    .children(starters),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod intro_tests {
    use super::tagline;
    use kanto_contracts::bots::Bot;

    fn bot(tag: Option<&str>, instructions: &str) -> Bot {
        let mut bot: Bot = serde_json::from_value(serde_json::json!({
            "id": "b1", "name": "Juno", "icon": "", "instructions": instructions,
            "agent_id": "build", "provider": "", "model": "", "thinking_variant": "medium",
            "created_at": 0
        }))
        .expect("a bot from its required fields");
        bot.tag = tag.map(str::to_owned);
        bot
    }

    #[test]
    fn the_intro_line_is_the_tag_then_the_first_instruction_line() {
        assert_eq!(
            tagline(&bot(Some(" Plans trips "), "Be kind")),
            "Plans trips"
        );
        assert_eq!(
            tagline(&bot(Some("  "), "Watches prices\nDaily")),
            "Watches prices"
        );
        assert_eq!(tagline(&bot(None, "")), "Your bot");
    }
}
