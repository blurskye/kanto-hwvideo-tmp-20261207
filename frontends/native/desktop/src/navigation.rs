//! Workspace commands, the command palette and the Ctrl+Space key menu.
use crate::{
    composer::{
        input::{InputEvent, TextInput},
        Category,
    },
    theme::{px, Theme, ROW, TEXT_BASE},
};
use gpui::{
    div, hsla, point, prelude::*, BoxShadow, ClickEvent, Context, Entity, EventEmitter, Focusable,
    IntoElement, KeyDownEvent, MouseButton, Render, ScrollHandle, SharedString, Window,
};

pub(crate) const SEARCH_ROW_RADIUS: f32 = 4.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Stop,
    NewChat,
    AddProject,
    FocusComposer,
    Search,
    Shortcuts,
    Reasoning,
    Copy,
    FocusLeft,
    FocusDown,
    FocusUp,
    FocusRight,
    Sidebar,
    Dashboard,
    Model,
    Agent,
    Effort,
    Settings,
    Tools,
    CloseTab,
    PreviousTab,
    NextTab,
    SidePanel,
    Commands,
    Call,
    NewTab,
    AddressBar,
    NextSubagent,
    MainChat,
    PageBack,
    PageForward,
    PageReload,
    Files,
    GoToFile,
    PreviousFile,
    NextFile,
    CloseFile,
    TerminalBelow,
    ShowSubagents,
}

/// What the open side panel shows, for the leader's Website and Editor groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelShows {
    Website,
    Editor,
}

impl Command {
    pub const ALL: [Self; 39] = [
        Self::Stop,
        Self::NewChat,
        Self::AddProject,
        Self::FocusComposer,
        Self::Search,
        Self::Sidebar,
        Self::Dashboard,
        Self::Model,
        Self::Agent,
        Self::Effort,
        Self::Settings,
        Self::Shortcuts,
        Self::Tools,
        Self::Reasoning,
        Self::Copy,
        Self::FocusLeft,
        Self::FocusDown,
        Self::FocusUp,
        Self::FocusRight,
        Self::CloseTab,
        Self::PreviousTab,
        Self::NextTab,
        Self::SidePanel,
        Self::Commands,
        Self::Call,
        Self::NewTab,
        Self::AddressBar,
        Self::NextSubagent,
        Self::MainChat,
        Self::ShowSubagents,
        Self::PageBack,
        Self::PageForward,
        Self::PageReload,
        Self::Files,
        Self::GoToFile,
        Self::PreviousFile,
        Self::NextFile,
        Self::CloseFile,
        Self::TerminalBelow,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Stop => "Stop generating",
            Self::NewChat => "New chat",
            Self::AddProject => "Add project",
            Self::FocusComposer => "Focus composer",
            Self::Search => "Search chats",
            Self::Shortcuts => "All shortcuts",
            Self::Reasoning => "Show thinking",
            Self::Copy => "Copy last response",
            Self::FocusLeft => "Focus left",
            Self::FocusDown => "Focus down",
            Self::FocusUp => "Focus up",
            Self::FocusRight => "Focus right",
            Self::Sidebar => "Sidebar",
            Self::Dashboard => "Dashboard",
            Self::Model => "Choose model",
            Self::Agent => "Choose main agent",
            Self::Effort => "Choose effort",
            Self::Settings => "Settings",
            Self::Tools => "Cycle tool view",
            Self::CloseTab => "Close tab",
            Self::PreviousTab => "Previous tab",
            Self::NextTab => "Next tab",
            Self::SidePanel => "Side panel",
            Self::Commands => "All commands",
            Self::Call => "Call",
            Self::NewTab => "New tab",
            Self::AddressBar => "Address bar",
            Self::NextSubagent => "Next subagent",
            Self::MainChat => "Main chat",
            Self::PageBack => "Back",
            Self::PageForward => "Forward",
            Self::PageReload => "Reload",
            Self::Files => "Files",
            Self::GoToFile => "Go to file",
            Self::PreviousFile => "Previous file",
            Self::NextFile => "Next file",
            Self::CloseFile => "Close file",
            Self::TerminalBelow => "Terminal below",
            Self::ShowSubagents => "Show subagents",
        }
    }
    pub fn shortcut(self) -> Option<String> {
        let action = shortcut_catalog()
            .find(|spec| Self::from_shortcut(spec.action) == Some(self))?
            .action;
        crate::settings::shortcut_label(action)
    }

    fn needs_chat(self) -> bool {
        matches!(
            self,
            Self::Stop
                | Self::FocusComposer
                | Self::Reasoning
                | Self::Copy
                | Self::FocusDown
                | Self::FocusUp
                | Self::FocusRight
                | Self::Model
                | Self::Agent
                | Self::Effort
                | Self::Tools
                | Self::SidePanel
                | Self::AddressBar
                | Self::NextSubagent
                | Self::MainChat
                | Self::ShowSubagents
        ) || self.panel().is_some()
    }

    /// The panel tab a Website or Editor command acts on; it is offered only while the panel
    /// shows that tab (mock leaderGroups).
    pub fn panel(self) -> Option<PanelShows> {
        match self {
            Self::PageBack | Self::PageForward | Self::PageReload => Some(PanelShows::Website),
            Self::Files
            | Self::GoToFile
            | Self::PreviousFile
            | Self::NextFile
            | Self::CloseFile
            | Self::TerminalBelow => Some(PanelShows::Editor),
            _ => None,
        }
    }

    pub fn category(self) -> Option<Category> {
        match self {
            Self::Model => Some(Category::Model),
            Self::Agent => Some(Category::Agent),
            Self::Effort => Some(Category::Effort),
            _ => None,
        }
    }
    pub(crate) fn from_shortcut(action: ShortcutAction) -> Option<Self> {
        use ShortcutAction::*;
        Some(match action {
            RunStop => Self::Stop,
            CommandPalette => Self::Commands,
            NewChat => Self::NewChat,
            AddProject => Self::AddProject,
            FocusComposer => Self::FocusComposer,
            SearchChats => Self::Search,
            ToggleSidebar => Self::Sidebar,
            OpenDashboard => Self::Dashboard,
            SelectModel => Self::Model,
            SelectMainAgent => Self::Agent,
            SelectThinking => Self::Effort,
            OpenSettings => Self::Settings,
            ShowShortcuts => Self::Shortcuts,
            ToggleTools => Self::Tools,
            ToggleReasoning => Self::Reasoning,
            CopyLastResponse => Self::Copy,
            FocusLeft => Self::FocusLeft,
            FocusDown => Self::FocusDown,
            FocusUp => Self::FocusUp,
            FocusRight => Self::FocusRight,
            NewTab => Self::NewTab,
            CloseTab => Self::CloseTab,
            PreviousTab => Self::PreviousTab,
            NextTab => Self::NextTab,
            TogglePanel => Self::SidePanel,
            FocusAddress => Self::AddressBar,
            NextSubagent => Self::NextSubagent,
            MainChat => Self::MainChat,
            ShowSubagents => Self::ShowSubagents,
            PageBack => Self::PageBack,
            PageForward => Self::PageForward,
            PageReload => Self::PageReload,
            FocusFiles => Self::Files,
            GoToFile => Self::GoToFile,
            PreviousFile => Self::PreviousFile,
            NextFile => Self::NextFile,
            CloseFile => Self::CloseFile,
            TerminalBelow => Self::TerminalBelow,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy)]
pub enum PaletteEvent {
    Choose(Command),
    Close,
}
pub struct Palette {
    chat: Option<Entity<crate::chat::ChatView>>,
    run_active: bool,
    _run: Option<gpui::Subscription>,
    input: Entity<TextInput>,
    highlighted: Option<Command>,
    scroll: ScrollHandle,
    opened: bool,
    closing: Option<(std::time::Instant, PaletteEvent)>,
    entered: std::time::Instant,
}
impl EventEmitter<PaletteEvent> for Palette {}
impl Palette {
    pub fn new(chat: Option<Entity<crate::chat::ChatView>>, cx: &mut Context<Self>) -> Self {
        let run_active = chat.as_ref().is_some_and(|chat| chat.read(cx).running());
        let run = chat.as_ref().map(|chat| {
            cx.observe(chat, |palette, chat, cx| {
                let running = chat.read(cx).running();
                if running != palette.run_active {
                    palette.run_active = running;
                    let rows = palette.rows(cx);
                    if let Some(index) = palette.highlighted_index(&rows) {
                        palette.select(&rows, index);
                    }
                    cx.notify();
                }
            })
        });
        let input = cx.new(|cx| TextInput::new(cx, "Search commands…", false, false));
        cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if this.closing.is_some() {
                return;
            }
            let rows = this.rows(cx);
            let index = this.highlighted_index(&rows);
            match event {
                InputEvent::Changed => this.select(&rows, 0),
                InputEvent::Up => this.select(&rows, index.unwrap_or(0).saturating_sub(1)),
                InputEvent::Down => this.select(
                    &rows,
                    (index.unwrap_or(0) + 1).min(rows.len().saturating_sub(1)),
                ),
                InputEvent::Submit => {
                    if let Some(command) = index.map(|index| rows[index]) {
                        this.close(PaletteEvent::Choose(command), cx);
                    }
                }
            }
            cx.notify();
        })
        .detach();
        Self {
            chat,
            run_active,
            _run: run,
            input,
            highlighted: None,
            scroll: ScrollHandle::new(),
            opened: true,
            closing: None,
            entered: std::time::Instant::now(),
        }
    }
    pub(crate) fn close(&mut self, event: PaletteEvent, cx: &mut Context<Self>) {
        self.close_with_motion(event, crate::settings::prefs::reduces_motion(), cx);
    }

    pub(crate) fn close_with_motion(
        &mut self,
        event: PaletteEvent,
        reduce_motion: bool,
        cx: &mut Context<Self>,
    ) {
        if self.closing.is_some() {
            return;
        }
        if reduce_motion {
            cx.emit(event);
        } else {
            self.closing = Some((std::time::Instant::now(), event));
            cx.notify();
        }
    }
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }
    fn highlighted_index(&self, rows: &[Command]) -> Option<usize> {
        self.highlighted
            .and_then(|highlighted| rows.iter().position(|&command| command == highlighted))
            .or_else(|| (!rows.is_empty()).then_some(0))
    }

    fn select(&mut self, rows: &[Command], index: usize) {
        self.highlighted = rows.get(index).copied();
        if self.highlighted.is_some() {
            self.scroll.scroll_to_item(index + 1); // The heading is the first child.
        }
    }

    fn rows(&self, cx: &gpui::App) -> Vec<Command> {
        let panel = self
            .chat
            .as_ref()
            .and_then(|chat| chat.read(cx).panel_shows(cx));
        matching_commands(
            self.input.read(cx).text(),
            self.chat.is_some(),
            self.run_active,
            panel,
        )
    }
}
fn matching_commands(
    query: &str,
    has_chat: bool,
    run_active: bool,
    panel: Option<PanelShows>,
) -> Vec<Command> {
    let query = query.trim().to_lowercase();
    Command::ALL
        .into_iter()
        .filter(|command| {
            (!command.needs_chat() || has_chat)
                && (*command != Command::Stop || run_active)
                && command.panel().is_none_or(|wanted| panel == Some(wanted))
                && command.title().to_lowercase().contains(&query)
        })
        .collect()
}
impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.opened) {
            window.focus(&self.input.read(cx).focus_handle(cx));
        }
        let leaving = self.closing.map_or(0., |(started, event)| {
            let progress = started.elapsed().as_secs_f32() / crate::motion::FAST.as_secs_f32();
            if progress >= 1. || !theme.motion {
                cx.emit(event);
                1.
            } else {
                window.request_animation_frame();
                crate::motion::ease_in(progress)
            }
        });
        let elapsed = self.entered.elapsed().as_secs_f32();
        let progress = |duration: std::time::Duration| {
            if theme.motion {
                crate::motion::ease_out(elapsed / duration.as_secs_f32())
            } else {
                1.
            }
        };
        let travel = progress(crate::motion::SLOW);
        let opacity = progress(crate::motion::BASE);
        let backdrop = progress(crate::motion::FAST);
        if theme.motion && elapsed < crate::motion::SLOW.as_secs_f32() {
            window.request_animation_frame();
        }
        let scale = 0.98 + 0.02 * travel * (1. - leaving);
        let px = |value| crate::theme::px(value * scale);
        let mut rows = div()
            .id("command-rows")
            .max_h(px(432.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(4.))
            .pb(px(9.));
        rows = rows.child(
            div()
                .px(px(8.))
                .py(px(2.))
                .text_size(px(10.8))
                .line_height(px(18.))
                .text_color(theme.muted)
                .child("Commands"),
        );
        let choices = self.rows(cx);
        self.highlighted = self.highlighted_index(&choices).map(|index| choices[index]);
        if choices.is_empty() {
            rows = rows.child(
                div()
                    .p(px(12.))
                    .text_color(theme.muted)
                    .child("No matching commands."),
            );
        }
        for command in choices {
            let active = self.highlighted == Some(command);
            let focus = window
                .use_keyed_state(
                    SharedString::from(format!("command-focus-{command:?}")),
                    cx,
                    |_, cx| cx.focus_handle(),
                )
                .read(cx)
                .clone();
            let focused = focus.is_focused(window);
            rows = rows.child(
                crate::motion::feedback(
                    div().id(SharedString::from(format!("command-{command:?}"))),
                    if active {
                        theme.hover
                    } else {
                        gpui::transparent_black()
                    },
                    theme.hover,
                    theme.hover,
                    theme.motion,
                )
                .foreground(
                    if active { theme.text } else { theme.secondary },
                    theme.text,
                    theme.text,
                )
                .timing(crate::motion::HOVER, crate::motion::ease)
                .h(px(ROW))
                .flex_none()
                .px(px(8.))
                .rounded(px(SEARCH_ROW_RADIUS))
                .relative()
                .track_focus(&focus)
                .on_mouse_down(MouseButton::Left, move |_, window, _| window.focus(&focus))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(TEXT_BASE))
                .line_height(px(19.))
                .text_color(if active { theme.text } else { theme.secondary })
                .cursor_pointer()
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.highlighted != Some(command) {
                        this.highlighted = Some(command);
                        cx.notify();
                    }
                }))
                .child(div().w(px(16.)).flex_none())
                .child(div().flex_1().child(command.title()))
                .children(command.shortcut().map(|shortcut| {
                    div()
                        .text_size(px(9.9))
                        .line_height(px(15.))
                        .text_color(theme.muted)
                        .child(shortcut)
                }))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(SEARCH_ROW_RADIUS))
                        .when(focused, |ring| {
                            ring.border_2().border_color(theme.secondary)
                        }),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                        cx.stop_propagation();
                        this.close(PaletteEvent::Choose(command), cx);
                    }
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.close(PaletteEvent::Choose(command), cx)
                })),
            );
        }
        div()
            .id("command-palette")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000066))
            .opacity(backdrop * (1. - leaving))
            .on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| this.close(PaletteEvent::Close, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(PaletteEvent::Close, cx);
                }
            }))
            .child(
                div()
                    .w(px(560.))
                    .max_h(px(477.))
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.line_strong)
                    .bg(theme.panel)
                    .overflow_hidden()
                    .shadow(vec![
                        BoxShadow {
                            color: hsla(0., 0., 0., 0.12),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                        },
                        BoxShadow {
                            color: hsla(0., 0., 0., 0.18),
                            offset: point(px(0.), px(8.)),
                            blur_radius: px(24.),
                            spread_radius: px(0.),
                        },
                    ])
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(43.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .px(px(11.))
                            .py(px(7.))
                            .text_size(px(12.6))
                            .child(self.input.clone()),
                    )
                    .child(rows)
                    .relative()
                    .opacity(opacity)
                    .top(px(4. * (1. - travel + leaving))),
            )
    }
}

use kanto_frontend_shared::commands::shortcuts::{shortcut_catalog, ShortcutAction};

/// The leader menu's rows by group, as the mock's leaderGroups: Tabs, then Website or Editor
/// while the panel shows that kind of tab, then General. Main chat keeps its key but has no row.
fn leader_groups(panel: Option<PanelShows>) -> Vec<(&'static str, Vec<(&'static str, Command)>)> {
    let group_of = |category: &'static str| match category {
        "Tabs" | "Website" | "Editor" => category,
        _ => "General",
    };
    ["Tabs", "Website", "Editor", "General"]
        .into_iter()
        .filter(|name| match *name {
            "Website" => panel == Some(PanelShows::Website),
            "Editor" => panel == Some(PanelShows::Editor),
            _ => true,
        })
        .map(|name| {
            let rows = shortcut_catalog()
                .filter(|spec| group_of(spec.category) == name)
                .filter_map(|spec| {
                    Some((
                        spec.action.leader_key()?,
                        Command::from_shortcut(spec.action)?,
                    ))
                })
                .filter(|(_, command)| *command != Command::MainChat)
                .collect::<Vec<_>>();
            (name, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

pub fn leader_menu(
    theme: Theme,
    panel: Option<PanelShows>,
    on_choose: impl Fn(Command, &mut Window, &mut gpui::App) + Clone + 'static,
) -> impl IntoElement {
    // The mock's sizes at the desktop's 0.9: groups wrap 8px by 32px apart.
    let mut groups = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap_x(px(28.8))
        .gap_y(px(7.2));
    for (name, commands) in leader_groups(panel) {
        let mut group = div().flex().flex_col().gap(px(2.7)).child(
            div()
                .mb(px(3.6))
                .text_size(px(10.8))
                .line_height(px(14.))
                .text_color(theme.muted)
                .child(name),
        );
        for (key, command) in commands {
            let choose = on_choose.clone();
            group = group.child(
                div()
                    .id(SharedString::from(format!("leader-{command:?}")))
                    .cursor_pointer()
                    .rounded(px(4.))
                    .hover(move |style| style.bg(theme.hover))
                    .on_click(move |_, window, cx| choose(command, window, cx))
                    .flex()
                    .items_center()
                    .gap(px(8.1))
                    .text_size(px(11.7))
                    .whitespace_nowrap()
                    .text_color(theme.secondary)
                    .child(
                        div()
                            .min_w(px(18.))
                            .h(px(18.))
                            .px(px(3.6))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(4.5))
                            .text_size(px(10.8))
                            .text_color(theme.text)
                            .child(key.to_uppercase()),
                    )
                    .child(command.title()),
            );
        }
        groups = groups.child(group);
    }
    div()
        .absolute()
        .bottom(px(14.4))
        .left_0()
        .w_full()
        .px(px(14.4))
        .flex()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "leader-menu".into())
                .max_w_full()
                .px(px(18.))
                .py(px(12.6))
                .border_1()
                .border_color(theme.line)
                .rounded(px(10.8))
                .bg(theme.raised)
                .shadow(crate::theme::shadow(theme))
                .child(groups),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_rows_use_the_desktop_height_and_radius() {
        assert_eq!((ROW, SEARCH_ROW_RADIUS), (28., 4.));
    }
    #[test]
    fn palette_filters_real_commands_case_insensitively() {
        assert_eq!(
            matching_commands("  MODEL ", true, false, None),
            vec![Command::Model]
        );
        assert!(matching_commands("model", false, false, None).is_empty());
        assert_eq!(
            matching_commands("focus composer", true, false, None),
            vec![Command::FocusComposer]
        );
        assert_eq!(
            matching_commands("tab", true, false, None),
            vec![
                Command::CloseTab,
                Command::PreviousTab,
                Command::NextTab,
                Command::NewTab
            ]
        );
        assert!(matching_commands("workflow", true, false, None).is_empty());
    }
    #[test]
    fn removed_sidebar_search_has_no_native_command_or_shortcut() {
        assert!(matching_commands("search projects", true, false, None).is_empty());
        assert_eq!(Command::from_shortcut(ShortcutAction::SearchProjects), None);
        assert_eq!(
            matching_commands("search", true, false, None),
            [Command::Search]
        );
    }

    #[test]
    fn palette_offers_stop_only_during_a_run() {
        assert!(matching_commands("stop", true, false, None).is_empty());
        assert_eq!(
            matching_commands("stop", true, true, None),
            vec![Command::Stop]
        );
        assert!(matching_commands("stop", false, true, None).is_empty());
    }
    #[test]
    fn panel_keys_show_only_for_the_tab_the_panel_shows() {
        let names = |panel| {
            leader_groups(panel)
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(None), ["Tabs", "General"]);
        assert_eq!(
            names(Some(PanelShows::Website)),
            ["Tabs", "Website", "General"]
        );
        assert_eq!(
            names(Some(PanelShows::Editor)),
            ["Tabs", "Editor", "General"]
        );
        let editor = leader_groups(Some(PanelShows::Editor));
        let keys = editor[1].1.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        assert_eq!(keys, ["e", "o", "[", "]", "x", "j"]);
        let general = &editor[2].1;
        assert!(general
            .iter()
            .any(|(_, command)| *command == Command::ShowSubagents));
        assert!(general
            .iter()
            .all(|(_, command)| *command != Command::MainChat));
        assert!(matching_commands("reload", true, false, None).is_empty());
        assert_eq!(
            matching_commands("reload", true, false, Some(PanelShows::Website)),
            [Command::PageReload]
        );
    }

    #[test]
    fn every_leader_key_is_unique() {
        let keys: Vec<_> = shortcut_catalog()
            .filter_map(|spec| spec.action.leader_key())
            .collect();
        let unique: std::collections::HashSet<_> = keys.iter().collect();
        assert_eq!(keys.len(), unique.len());
    }
}
