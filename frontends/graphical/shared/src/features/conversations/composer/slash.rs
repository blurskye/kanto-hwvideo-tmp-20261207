//! Slash-command completion for the desktop and mobile composers.

use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_frontend_shared::commands::slash::{self, SlashCommand};

/// Composer-local completion state. Call unconditionally once per render.
#[derive(Clone)]
pub(crate) struct SlashMenu {
    commands: Vec<SlashCommand>,
    selected: Signal<usize>,
    dismissed: Signal<bool>,
}

pub(crate) fn use_slash_menu(input: &str) -> SlashMenu {
    SlashMenu {
        commands: slash::completions(input),
        selected: use_signal(|| 0),
        dismissed: use_signal(|| false),
    }
}

impl SlashMenu {
    pub(crate) fn open(&self) -> bool {
        !(self.dismissed)() && !self.commands.is_empty()
    }

    pub(crate) fn rows(&self) -> Vec<SlashCommand> {
        self.commands.clone()
    }

    pub(crate) fn selected(&self) -> usize {
        (self.selected)().min(self.commands.len().saturating_sub(1))
    }

    pub(crate) fn select(&mut self, index: usize) {
        self.selected
            .set(index.min(self.commands.len().saturating_sub(1)));
    }

    /// Typing again re-enables a surface dismissed with Escape.
    pub(crate) fn rearm(&mut self) {
        if (self.dismissed)() {
            self.dismissed.set(false);
        }
    }

    pub(crate) fn accept(&mut self, mut app: Signal<AppState>, command: SlashCommand) {
        app.with_mut(|state| {
            state.chat.draft_activity.edited();
            state.chat.input = format!("{} ", command.name);
        });
        self.selected.set(0);
        self.dismissed.set(false);
    }

    /// Returns true when the completion surface consumed the key.
    pub(crate) fn handle_key(
        &mut self,
        app: Signal<AppState>,
        event: &KeyboardEvent,
        input: &str,
    ) -> bool {
        if !self.open() {
            return false;
        }
        match event.key() {
            Key::ArrowDown => {
                event.prevent_default();
                event.stop_propagation();
                let len = self.commands.len();
                self.selected.set(((self.selected)() + 1) % len);
                true
            }
            Key::ArrowUp => {
                event.prevent_default();
                event.stop_propagation();
                let len = self.commands.len();
                self.selected.set(((self.selected)() + len - 1) % len);
                true
            }
            Key::Tab => {
                event.prevent_default();
                event.stop_propagation();
                let command = self.commands[self.selected()];
                self.accept(app, command);
                true
            }
            Key::Enter if crate::features::draft::submit_key(event) => {
                // A fully typed command submits; a partial one completes.
                if slash::typed(input).is_some() {
                    return false;
                }
                event.prevent_default();
                event.stop_propagation();
                let command = self.commands[self.selected()];
                self.accept(app, command);
                true
            }
            Key::Escape => {
                event.prevent_default();
                event.stop_propagation();
                self.dismissed.set(true);
                true
            }
            _ => false,
        }
    }
}

#[component]
pub(crate) fn SlashMenuList(
    commands: Vec<SlashCommand>,
    selected: usize,
    on_highlight: EventHandler<usize>,
    on_pick: EventHandler<SlashCommand>,
) -> Element {
    if commands.is_empty() {
        return rsx! {};
    }
    rsx! {
        CompletionList { label: "Slash commands",
            for (index, command) in commands.into_iter().enumerate() {
                Button {
                    key: "{command.name}",
                    class: "kanto-search-row",
                    r#type: "button",
                    role: "option",
                    aria_selected: index == selected,
                    onmousedown: move |event: MouseEvent| event.prevent_default(),
                    onmouseenter: move |_| on_highlight.call(index),
                    onclick: move |_| on_pick.call(command),
                    span { class: "shrink-0 font-medium text-kanto-primary", "{command.name}" }
                    span { class: "shrink-0 text-[12px] text-kanto-muted", "{command.args}" }
                    span { class: "min-w-0 flex-1 truncate text-right text-[12px] text-kanto-muted", "{command.description}" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn CompletionList(
    label: &'static str,
    #[props(default)] id: Option<String>,
    #[props(default)] class: &'static str,
    children: Element,
) -> Element {
    rsx! {
        Div {
            class: "slash-completion dropdown-menu-in absolute bottom-[calc(100%+8px)] left-0 z-[70] w-full rounded-xl border border-kanto-border bg-kanto-panel p-1 shadow-[0_16px_38px_rgba(0,0,0,.24)] {class}",
            role: "listbox", id, aria_label: label,
            {children}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_renders_each_match_as_a_selectable_option() {
        fn fixture() -> Element {
            rsx! {
                SlashMenuList {
                    commands: slash::completions("/"),
                    selected: 1,
                    on_highlight: |_| {},
                    on_pick: |_| {},
                }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("role=\"option\"").count(), 2, "{html}");
        assert!(html.contains("/plan"));
        assert!(html.contains("/goal"));
        assert_eq!(html.matches("aria-selected=true").count(), 1, "{html}");
    }

    #[test]
    fn finished_command_token_hides_the_menu() {
        fn fixture() -> Element {
            rsx! {
                SlashMenuList {
                    commands: slash::completions("/plan inspect the parser"),
                    selected: 0,
                    on_highlight: |_| {},
                    on_pick: |_| {},
                }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("role=\"listbox\""), "{html}");
    }
}
