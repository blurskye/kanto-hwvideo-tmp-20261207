//! The engine's own fields and the bot's approval choice.
use super::*;
use crate::settings::layout::{compact_row, select, switch, CONTROL};
use gpui::{Div, SharedString};
use kanto_contracts::bots::{BotScope, EngineConfig};

/// What "Ask before risky commands" covers.
const RISKY: &str =
    "Deleting outside its copy, pushing or publishing, spending money, sending messages as you";

/// Where a bot can run, Sandbox first since a new bot runs there. Images and sizes are Kanto's
/// to pick, never the bot's settings.
fn engines() -> [EngineConfig; 4] {
    [
        EngineConfig::default(),
        EngineConfig::Host,
        EngineConfig::container(),
        EngineConfig::VirtualMachine {},
    ]
}

/// Where a new bot runs until you pick: a sandbox on this machine, offline.
pub(super) fn default_engine() -> EngineConfig {
    EngineConfig::default()
}

/// The engine's name on the bot's page, its row and the conflict review.
pub(in crate::settings) fn engine_label(engine: &EngineConfig) -> &'static str {
    match engine {
        EngineConfig::Sandbox { .. } => "Sandbox",
        EngineConfig::Host => "This machine",
        EngineConfig::Container { .. } => "Podman",
        EngineConfig::VirtualMachine {} => "Virtual machine",
    }
}

/// The engine switches: Network for a sandbox or Podman, Desktop for Podman.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EngineSwitch {
    Network,
    Desktop,
}

impl BotsPage {
    fn choose_engine(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let (Some(editor), Some(engine)) = (&mut self.editor, engines().get(index)) {
            if editor.draft.engine.kind() == engine.kind() {
                return;
            }
            editor.draft.engine = engine.clone();
            cx.notify();
        }
    }

    fn flip_engine(&mut self, which: EngineSwitch, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            match (&mut editor.draft.engine, which) {
                (EngineConfig::Sandbox { network }, EngineSwitch::Network)
                | (EngineConfig::Container { network, .. }, EngineSwitch::Network) => {
                    *network = !*network
                }
                (EngineConfig::Container { desktop, .. }, EngineSwitch::Desktop) => {
                    *desktop = !*desktop
                }
                _ => return,
            }
            cx.notify();
        }
    }

    fn engine_switch(
        &self,
        which: EngineSwitch,
        on: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, title, meta) = match which {
            EngineSwitch::Network => ("bot-network", "Network", ""),
            EngineSwitch::Desktop => (
                "bot-desktop",
                "Desktop",
                "Desktop starts when needed, stops when idle",
            ),
        };
        let normal = if on { theme.text } else { theme.line_strong };
        let control = switch(id, on, theme)
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.flip_engine(which, cx)))
            .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    page.flip_engine(which, cx);
                }
            }));
        // The switch's thumb already owns its 150ms CSS-ease travel.
        compact_row(
            title,
            meta,
            crate::motion::feedback(control, normal, normal, normal, theme.motion)
                .focus_outline(theme.secondary)
                .focus_outline_style(1., 2., 8.),
            theme,
        )
    }

    pub(super) fn engine_section(
        &self,
        theme: Theme,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let engine = &editor.draft.engine;
        let kinds = engines();
        let mut labels: Vec<SharedString> = kinds.iter().map(|e| engine_label(e).into()).collect();
        let mut selected = kinds.iter().position(|e| e.kind() == engine.kind());
        if selected.is_none() {
            selected = Some(labels.len());
            labels.push(engine_label(engine).into());
        }
        let picker = select(
            "bot-engine",
            CONTROL,
            &labels,
            selected,
            editor.model_menu == Some("engine"),
            self.busy,
            theme,
            cx,
            |page, open, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.model_menu = open.then_some("engine");
                }
                cx.notify();
            },
            Self::choose_engine,
        );
        let mut rows = vec![compact_row("Runs in", "", picker, theme)];
        match engine {
            EngineConfig::Sandbox { network } => {
                rows.push(self.engine_switch(EngineSwitch::Network, *network, theme, cx))
            }
            EngineConfig::Container {
                network, desktop, ..
            } => {
                rows.push(self.engine_switch(EngineSwitch::Network, *network, theme, cx));
                rows.push(self.engine_switch(EngineSwitch::Desktop, *desktop, theme, cx));
            }
            _ => {}
        }
        rows.push(self.approval_row(theme, cx));
        let hooks = self.editor.as_ref().map_or(0, |editor| editor.hooks);
        let mut body = card(theme);
        let last = rows.len() - 1;
        for (index, row) in rows.into_iter().enumerate() {
            body = body.child(row.when(index != last || hooks > 0, |s| {
                s.border_b_1().border_color(theme.line)
            }));
        }
        if hooks > 0 {
            body = body.child(
                crate::settings::layout::link_row(
                    "bot-hooks",
                    crate::settings::layout::row_icon(crate::icons::KIT_BOLT, theme)
                        .into_any_element(),
                    "Hooks",
                    hooks_meta(hooks),
                    None,
                    true,
                    theme,
                )
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(super::super::OpenHooks))),
            );
        }
        compact_section("Where it runs", div(), body, theme).into_any_element()
    }

    fn choose_approval(&mut self, ask: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if ask {
                if !editor.draft.ask_first.contains(&BotScope::Commands) {
                    editor.draft.ask_first.push(BotScope::Commands);
                }
            } else {
                editor
                    .draft
                    .ask_first
                    .retain(|scope| *scope != BotScope::Commands);
            }
            cx.notify();
        }
    }

    /// "Ask before risky commands": the bot asks you first before anything on the risky list.
    fn approval_row(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let editor = self.editor.as_ref().unwrap();
        let on = editor.draft.ask_first.contains(&BotScope::Commands);
        let control = switch("bot-ask-risky", on, theme).on_click(
            cx.listener(move |page, _: &ClickEvent, _, cx| page.choose_approval(!on, cx)),
        );
        compact_row("Ask before risky commands", RISKY, control, theme)
    }
}

/// The Hooks row's line: how many saved hooks are scoped to this bot.
fn hooks_meta(count: u64) -> String {
    format!("{count} for this bot")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooks_row_counts_this_bots_hooks() {
        assert_eq!(hooks_meta(1), "1 for this bot");
        assert_eq!(hooks_meta(3), "3 for this bot");
    }

    #[test]
    fn sandbox_leads_and_the_kinds_read_as_the_mock() {
        let labels = engines().map(|engine| engine_label(&engine));
        assert_eq!(
            labels,
            ["Sandbox", "This machine", "Podman", "Virtual machine"]
        );
        assert_eq!(default_engine(), engines()[0]);
    }

    #[gpui::test]
    fn engine_and_approval_changes_are_sent_and_keep_other_fields(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            let bot: Bot = serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent", "avatar_seed":"face",
                "instructions":"Read carefully", "agent_id":"coding", "provider":"p", "model":"exact", "thinking_variant":"High",
                "projects":[{"projectId":"lab"}], "anyProject":true, "secrets":[{"id":"key"}]
            })).unwrap();
            let mut expected = super::super::from_bot(&bot);
            page.bots = Some(vec![bot]);
            page.open(Some(0), window, cx);
            page.choose_engine(2, cx);
            page.flip_engine(EngineSwitch::Desktop, cx);
            page.choose_approval(true, cx);
            let editor = page.editor.as_ref().unwrap();
            expected.engine = EngineConfig::Container {
                network: true,
                desktop: false,
            };
            expected.ask_first.push(BotScope::Commands);
            assert!(editor.can_save(false, cx));
            assert_eq!(editor.update_request(cx).unwrap().draft, expected);
        }).unwrap();
    }

    #[gpui::test]
    fn the_switches_only_change_the_engine_that_has_them(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            assert_eq!(page.editor.as_ref().unwrap().draft.engine, default_engine());
            page.flip_engine(EngineSwitch::Network, cx);
            page.flip_engine(EngineSwitch::Desktop, cx);
            let engine = &page.editor.as_ref().unwrap().draft.engine;
            assert_eq!(*engine, EngineConfig::Sandbox { network: true });
            page.choose_engine(1, cx);
            page.flip_engine(EngineSwitch::Network, cx);
            assert_eq!(
                page.editor.as_ref().unwrap().draft.engine,
                EngineConfig::Host
            );
        })
        .unwrap();
    }
}
