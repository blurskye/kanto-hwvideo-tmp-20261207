//! Shared keyboard action identities and default bindings.
//!
//! Clients own dispatch, but action names, labels, conflict rules, and effective
//! platform bindings live here so web, desktop, and terminal surfaces do not drift.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    SurfaceClose,
    RunStop,
    CommandPalette,
    NewChat,
    FocusComposer,
    AddSelection,
    SearchChats,
    SearchProjects,
    AddProject,
    ToggleSidebar,
    OpenDashboard,
    SelectModel,
    SelectMainAgent,
    SelectThinking,
    OpenSettings,
    ShowShortcuts,
    ToggleTools,
    ToggleReasoning,
    CopyLastResponse,
    FocusLeft,
    FocusDown,
    FocusUp,
    FocusRight,
    Leader,
    NextSubagent,
    MainChat,
    NewTab,
    CloseTab,
    PreviousTab,
    NextTab,
    TogglePanel,
    FocusAddress,
    PageBack,
    PageForward,
    PageReload,
    FocusFiles,
    GoToFile,
    CloseFile,
    PreviousFile,
    NextFile,
    TerminalBelow,
    ShowSubagents,
}

impl ShortcutAction {
    pub const REQUIRED_APP_ACTIONS: [Self; 17] = [
        Self::SurfaceClose,
        Self::RunStop,
        Self::CommandPalette,
        Self::NewChat,
        Self::FocusComposer,
        Self::AddSelection,
        Self::SearchChats,
        Self::SearchProjects,
        Self::ToggleSidebar,
        Self::SelectModel,
        Self::SelectMainAgent,
        Self::SelectThinking,
        Self::OpenSettings,
        Self::ShowShortcuts,
        Self::ToggleTools,
        Self::ToggleReasoning,
        Self::CopyLastResponse,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::SurfaceClose => "app.surface.close",
            Self::RunStop => "app.run.stop",
            Self::CommandPalette => "app.commands.open",
            Self::NewChat => "app.chat.new",
            Self::FocusComposer => "app.composer.focus",
            Self::AddSelection => "app.composer.addSelection",
            Self::SearchChats => "app.chat.search",
            Self::SearchProjects => "app.project.search",
            Self::AddProject => "app.project.add",
            Self::ToggleSidebar => "app.sidebar.toggle",
            Self::OpenDashboard => "app.dashboard.open",
            Self::SelectModel => "app.runtime.model.select",
            Self::SelectMainAgent => "app.runtime.mainAgent.select",
            Self::SelectThinking => "app.runtime.thinking.select",
            Self::OpenSettings => "app.settings.open",
            Self::ShowShortcuts => "app.shortcuts.show",
            Self::ToggleTools => "app.tools.expand",
            Self::ToggleReasoning => "app.reasoning.toggle",
            Self::CopyLastResponse => "app.message.copyLastFinal",
            Self::FocusLeft => "app.pane.left",
            Self::FocusDown => "app.pane.down",
            Self::FocusUp => "app.pane.up",
            Self::FocusRight => "app.pane.right",
            Self::Leader => "app.leader",
            Self::NextSubagent => "app.subagent.next",
            Self::MainChat => "app.subagent.main",
            Self::NewTab => "app.tab.new",
            Self::CloseTab => "app.tab.close",
            Self::PreviousTab => "app.tab.previous",
            Self::NextTab => "app.tab.next",
            Self::TogglePanel => "app.panel.toggle",
            Self::FocusAddress => "app.panel.address",
            Self::PageBack => "app.page.back",
            Self::PageForward => "app.page.forward",
            Self::PageReload => "app.page.reload",
            Self::FocusFiles => "app.editor.files",
            Self::GoToFile => "app.editor.goToFile",
            Self::CloseFile => "app.editor.closeFile",
            Self::PreviousFile => "app.editor.previousFile",
            Self::NextFile => "app.editor.nextFile",
            Self::TerminalBelow => "app.editor.terminal",
            Self::ShowSubagents => "app.subagents.show",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutSurface {
    App,
    Tui,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutPlatform {
    MacOs,
    WindowsLinux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub key: &'static str,
    pub primary: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

impl ShortcutBinding {
    const fn primary(key: &'static str) -> Self {
        Self {
            key,
            primary: true,
            control: false,
            alt: false,
            shift: false,
        }
    }

    const fn primary_shift(key: &'static str) -> Self {
        Self {
            shift: true,
            ..Self::primary(key)
        }
    }

    const fn control(key: &'static str) -> Self {
        Self {
            key,
            primary: false,
            control: true,
            alt: false,
            shift: false,
        }
    }

    const fn control_shift(key: &'static str) -> Self {
        Self {
            shift: true,
            ..Self::control(key)
        }
    }

    const fn shift(key: &'static str) -> Self {
        Self {
            key,
            primary: false,
            control: false,
            alt: false,
            shift: true,
        }
    }

    const fn bare(key: &'static str) -> Self {
        Self {
            key,
            primary: false,
            control: false,
            alt: false,
            shift: false,
        }
    }

    pub fn effective(self, platform: ShortcutPlatform) -> EffectiveBinding<'static> {
        EffectiveBinding {
            key: self.key,
            control: self.control || (self.primary && platform == ShortcutPlatform::WindowsLinux),
            meta: self.primary && platform == ShortcutPlatform::MacOs,
            alt: self.alt,
            shift: self.shift,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveBinding<'a> {
    pub key: &'a str,
    pub control: bool,
    pub meta: bool,
    pub alt: bool,
    pub shift: bool,
}

impl EffectiveBinding<'_> {
    pub fn matches(self, event: EffectiveBinding<'_>) -> bool {
        self.key.eq_ignore_ascii_case(event.key)
            && self.control == event.control
            && self.meta == event.meta
            && self.alt == event.alt
            && self.shift == event.shift
    }

    pub fn label(self, platform: ShortcutPlatform) -> String {
        let mut parts = Vec::new();
        if self.control {
            parts.push(if platform == ShortcutPlatform::MacOs {
                "⌃"
            } else {
                "Ctrl"
            });
        }
        if self.alt {
            parts.push(if platform == ShortcutPlatform::MacOs {
                "⌥"
            } else {
                "Alt"
            });
        }
        if self.shift {
            parts.push(if platform == ShortcutPlatform::MacOs {
                "⇧"
            } else {
                "Shift"
            });
        }
        if self.meta {
            parts.push("⌘");
        }
        let key = match self.key {
            "Escape" => "Esc".to_owned(),
            " " => "Space".to_owned(),
            "Tab" => "Tab".to_owned(),
            "," => ",".to_owned(),
            "/" => "/".to_owned(),
            value => value.to_ascii_uppercase(),
        };
        if platform == ShortcutPlatform::MacOs {
            format!("{}{key}", parts.join(""))
        } else if parts.is_empty() {
            key
        } else {
            format!("{}+{key}", parts.join("+"))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutSpec {
    pub action: ShortcutAction,
    pub title: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub allows_editable: bool,
    pub app_bindings: &'static [ShortcutBinding],
    pub tui_bindings: &'static [ShortcutBinding],
}

impl ShortcutSpec {
    pub fn bindings(self, surface: ShortcutSurface) -> &'static [ShortcutBinding] {
        match surface {
            ShortcutSurface::App => self.app_bindings,
            ShortcutSurface::Tui => self.tui_bindings,
        }
    }

    pub fn primary_label(
        self,
        surface: ShortcutSurface,
        platform: ShortcutPlatform,
    ) -> Option<String> {
        self.bindings(surface)
            .first()
            .map(|binding| binding.effective(platform).label(platform))
    }
}

const ESCAPE: &[ShortcutBinding] = &[ShortcutBinding::bare("Escape")];
const ESCAPE_OR_CONTROL_C: &[ShortcutBinding] = &[
    ShortcutBinding::bare("Escape"),
    ShortcutBinding::control("c"),
];
const APP_COMMANDS: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("p")];
const TUI_COMMANDS: &[ShortcutBinding] = &[ShortcutBinding::control("k")];
// Avoid browser-reserved primary+N and primary+L; the app bindings must work in webviews and tabs.
const APP_NEW_CHAT: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("o")];
const TUI_NEW_CHAT: &[ShortcutBinding] = &[ShortcutBinding::control("n")];
const APP_FOCUS: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("l")];
const APP_SEARCH: &[ShortcutBinding] = &[ShortcutBinding::primary("f")];
const APP_PROJECT_SEARCH: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("f")];
const TUI_SEARCH: &[ShortcutBinding] = &[ShortcutBinding::control("f")];
const APP_SIDEBAR: &[ShortcutBinding] = &[ShortcutBinding::primary("b")];
const TUI_SIDEBAR: &[ShortcutBinding] = &[ShortcutBinding::control("b")];
const APP_MODEL: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("m")];
// Ctrl+H/L belong to terminal pane navigation; keep model selection distinct.
const TUI_MODEL: &[ShortcutBinding] = &[ShortcutBinding::bare("F4")];
const APP_AGENT: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("a")];
const TUI_AGENT: &[ShortcutBinding] = &[ShortcutBinding::control_shift("a")];
const APP_THINKING: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("t")];
const TUI_THINKING: &[ShortcutBinding] = &[ShortcutBinding::shift("Tab")];
const APP_SETTINGS: &[ShortcutBinding] = &[ShortcutBinding::primary(",")];
const APP_HELP: &[ShortcutBinding] = &[ShortcutBinding::primary("/")];
const TUI_HELP: &[ShortcutBinding] = &[ShortcutBinding::control("/")];
const APP_TOOLS: &[ShortcutBinding] = &[ShortcutBinding::primary("o")];
const TUI_TOOLS: &[ShortcutBinding] = &[ShortcutBinding::control("o")];
const APP_REASONING: &[ShortcutBinding] = &[ShortcutBinding::primary("t")];
const TUI_REASONING: &[ShortcutBinding] = &[ShortcutBinding::control("t")];
const APP_COPY: &[ShortcutBinding] = &[ShortcutBinding::primary_shift("c")];
const NONE: &[ShortcutBinding] = &[];

pub const SHORTCUTS: &[ShortcutSpec] = &[
    ShortcutSpec {
        action: ShortcutAction::SurfaceClose,
        title: "Close",
        description: "Close the topmost dialog, picker, sheet, or sidebar",
        category: "Navigation",
        allows_editable: true,
        app_bindings: ESCAPE,
        tui_bindings: ESCAPE,
    },
    ShortcutSpec {
        action: ShortcutAction::RunStop,
        title: "Stop generating",
        description: "Safely cancel the active run when no surface is open",
        category: "Chat",
        allows_editable: true,
        app_bindings: ESCAPE,
        tui_bindings: ESCAPE_OR_CONTROL_C,
    },
    ShortcutSpec {
        action: ShortcutAction::CommandPalette,
        title: "Open commands",
        description: "Search every available keyboard action",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_COMMANDS,
        tui_bindings: TUI_COMMANDS,
    },
    ShortcutSpec {
        action: ShortcutAction::NewChat,
        title: "New chat",
        description: "Start a new conversation",
        category: "Chat",
        allows_editable: false,
        app_bindings: APP_NEW_CHAT,
        tui_bindings: TUI_NEW_CHAT,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusComposer,
        title: "Focus composer",
        description: "Move keyboard focus to the message composer",
        category: "Chat",
        allows_editable: false,
        app_bindings: APP_FOCUS,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::AddSelection,
        title: "Add to chat",
        description:
            "Add the text selected in an answer, the terminal, the editor or a page to your message",
        category: "Chat",
        allows_editable: true,
        app_bindings: &[ShortcutBinding {
            key: "e",
            primary: false,
            control: true,
            alt: false,
            shift: true,
        }],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::SearchChats,
        title: "Search chats",
        description: "Search all chat titles and messages on the selected machine",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_SEARCH,
        tui_bindings: TUI_SEARCH,
    },
    ShortcutSpec {
        action: ShortcutAction::SearchProjects,
        title: "Search projects",
        description: "Find and select a project",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_PROJECT_SEARCH,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::AddProject,
        title: "Add project",
        description: "Open the folder picker to add a project",
        category: "Navigation",
        allows_editable: false,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::ToggleSidebar,
        title: "Toggle sidebar",
        description: "Show or hide project navigation",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_SIDEBAR,
        tui_bindings: TUI_SIDEBAR,
    },
    ShortcutSpec {
        action: ShortcutAction::SelectModel,
        title: "Choose model",
        description: "Open the model picker for this chat",
        category: "Runtime",
        allows_editable: false,
        app_bindings: APP_MODEL,
        tui_bindings: TUI_MODEL,
    },
    ShortcutSpec {
        action: ShortcutAction::SelectMainAgent,
        title: "Choose Main agent",
        description: "Open the enabled Main agent picker",
        category: "Runtime",
        allows_editable: false,
        app_bindings: APP_AGENT,
        tui_bindings: TUI_AGENT,
    },
    ShortcutSpec {
        action: ShortcutAction::SelectThinking,
        title: "Choose thinking",
        description: "Open or cycle the reasoning effort",
        category: "Runtime",
        allows_editable: false,
        app_bindings: APP_THINKING,
        tui_bindings: TUI_THINKING,
    },
    ShortcutSpec {
        action: ShortcutAction::OpenSettings,
        title: "Open settings",
        description: "Open Kanto Bot settings",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_SETTINGS,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::ShowShortcuts,
        title: "Keyboard shortcuts",
        description: "Search the complete shortcut reference",
        category: "Navigation",
        allows_editable: false,
        app_bindings: APP_HELP,
        tui_bindings: TUI_HELP,
    },
    ShortcutSpec {
        action: ShortcutAction::ToggleTools,
        title: "Cycle tool view",
        description: "Switch between one-line tool summaries and full details",
        category: "Transcript",
        allows_editable: true,
        app_bindings: APP_TOOLS,
        tui_bindings: TUI_TOOLS,
    },
    ShortcutSpec {
        action: ShortcutAction::ToggleReasoning,
        title: "Toggle reasoning",
        description: "Reveal or hide reasoning blocks",
        category: "Transcript",
        allows_editable: false,
        app_bindings: APP_REASONING,
        tui_bindings: TUI_REASONING,
    },
    ShortcutSpec {
        action: ShortcutAction::CopyLastResponse,
        title: "Copy last response",
        description: "Copy the latest completed final answer",
        category: "Transcript",
        allows_editable: false,
        app_bindings: APP_COPY,
        tui_bindings: NONE,
    },
];

/// Actions with feature-specific dispatchers, exposed separately until a client wires them.
pub const NAVIGATION_SHORTCUTS: &[ShortcutSpec] = &[
    ShortcutSpec {
        action: ShortcutAction::OpenDashboard,
        title: "Dashboard",
        description: "Open Dashboard",
        category: "Navigation",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusLeft,
        title: "Focus left",
        description: "Move to the pane on the left",
        category: "Focus",
        allows_editable: true,
        app_bindings: &[ShortcutBinding::control("h")],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusDown,
        title: "Focus down",
        description: "Move to the pane below, or down a list",
        category: "Focus",
        allows_editable: true,
        app_bindings: &[ShortcutBinding::control("j")],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusUp,
        title: "Focus up",
        description: "Move to the pane above, or up a list",
        category: "Focus",
        allows_editable: true,
        app_bindings: &[ShortcutBinding::control("k")],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusRight,
        title: "Focus right",
        description: "Move to the pane on the right",
        category: "Focus",
        allows_editable: true,
        app_bindings: &[ShortcutBinding::control("l")],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::Leader,
        title: "Leader key",
        description: "Show the menu of single-key commands",
        category: "Focus",
        allows_editable: true,
        app_bindings: &[ShortcutBinding::control(" ")],
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::NextSubagent,
        title: "Next subagent",
        description: "Switch the chat to the next running subagent",
        category: "Subagents",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::ShowSubagents,
        title: "Show subagents",
        description: "This chat's agents, in the side panel",
        category: "Subagents",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::MainChat,
        title: "Main chat",
        description: "Switch back from a subagent to its chat",
        category: "Subagents",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::NewTab,
        title: "New tab",
        description: "Open a new tab where you are",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::CloseTab,
        title: "Close tab",
        description: "Close the tab where you are",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::PreviousTab,
        title: "Previous tab",
        description: "Go to the tab on the left",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::NextTab,
        title: "Next tab",
        description: "Go to the tab on the right",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::TogglePanel,
        title: "Side panel",
        description: "Show or hide the panel beside the chat",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusAddress,
        title: "Address bar",
        description: "Show the address bar and type in it",
        category: "Tabs",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::PageBack,
        title: "Back",
        description: "Go back in this website tab",
        category: "Website",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::PageForward,
        title: "Forward",
        description: "Go forward in this website tab",
        category: "Website",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::PageReload,
        title: "Reload",
        description: "Reload this website tab",
        category: "Website",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::FocusFiles,
        title: "Files",
        description: "Go to the file list, or hide it",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::GoToFile,
        title: "Go to file",
        description: "Search for a file by name",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::PreviousFile,
        title: "Previous file",
        description: "Go to the open file on the left",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::NextFile,
        title: "Next file",
        description: "Go to the open file on the right",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::CloseFile,
        title: "Close file",
        description: "Close the file you are looking at",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
    ShortcutSpec {
        action: ShortcutAction::TerminalBelow,
        title: "Terminal below",
        description: "Show a terminal under the code, or hide it",
        category: "Editor",
        allows_editable: true,
        app_bindings: NONE,
        tui_bindings: NONE,
    },
];

pub fn shortcut_catalog() -> impl Iterator<Item = &'static ShortcutSpec> {
    SHORTCUTS.iter().chain(NAVIGATION_SHORTCUTS)
}

impl ShortcutAction {
    /// Exact event key, including shifted printable keys.
    pub const fn leader_key(self) -> Option<&'static str> {
        match self {
            Self::CommandPalette => Some(":"),
            Self::NewChat => Some("n"),
            Self::AddProject => Some("i"),
            Self::ToggleSidebar => Some("s"),
            Self::OpenDashboard => Some("d"),
            Self::SelectModel => Some("m"),
            Self::OpenSettings => Some(","),
            Self::ShowShortcuts => Some("?"),
            Self::NextSubagent => Some("g"),
            Self::MainChat => Some("G"),
            Self::NewTab => Some("t"),
            Self::CloseTab => Some("w"),
            Self::PreviousTab => Some("h"),
            Self::NextTab => Some("l"),
            Self::TogglePanel => Some("p"),
            Self::FocusAddress => Some("a"),
            Self::PageBack => Some("b"),
            Self::PageForward => Some("f"),
            Self::PageReload => Some("r"),
            Self::FocusFiles => Some("e"),
            Self::GoToFile => Some("o"),
            Self::CloseFile => Some("x"),
            Self::PreviousFile => Some("["),
            Self::NextFile => Some("]"),
            Self::TerminalBelow => Some("j"),
            Self::ShowSubagents => Some("u"),
            _ => None,
        }
    }
}

pub fn shortcut_spec(action: ShortcutAction) -> &'static ShortcutSpec {
    shortcut_catalog()
        .find(|spec| spec.action == action)
        .expect("every shortcut action must have a specification")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortcutContext {
    pub editable: bool,
    pub surface_open: bool,
    pub run_active: bool,
}

pub fn resolve_shortcut(
    surface: ShortcutSurface,
    platform: ShortcutPlatform,
    context: ShortcutContext,
    event: EffectiveBinding<'_>,
) -> Option<ShortcutAction> {
    resolve_shortcut_with(context, |spec| {
        spec.bindings(surface)
            .iter()
            .any(|binding| binding.effective(platform).matches(event))
    })
}

/// Apply shared context/precedence rules to a client's effective bindings.
pub fn resolve_shortcut_with(
    context: ShortcutContext,
    mut matches: impl FnMut(&ShortcutSpec) -> bool,
) -> Option<ShortcutAction> {
    SHORTCUTS.iter().find_map(|spec| {
        if context.editable && !spec.allows_editable {
            return None;
        }
        let available = match spec.action {
            ShortcutAction::SurfaceClose => context.surface_open,
            ShortcutAction::RunStop => !context.surface_open && context.run_active,
            _ => true,
        };
        (available && matches(spec)).then_some(spec.action)
    })
}

pub fn binding_conflicts(
    surface: ShortcutSurface,
    platform: ShortcutPlatform,
) -> Vec<(ShortcutAction, ShortcutAction, EffectiveBinding<'static>)> {
    let mut conflicts = Vec::new();
    for (index, left) in SHORTCUTS.iter().enumerate() {
        for right in &SHORTCUTS[index + 1..] {
            for left_binding in left.bindings(surface) {
                for right_binding in right.bindings(surface) {
                    let left_binding = left_binding.effective(platform);
                    let right_binding = right_binding.effective(platform);
                    let contextual_escape = matches!(
                        (left.action, right.action),
                        (ShortcutAction::SurfaceClose, ShortcutAction::RunStop)
                    );
                    if left_binding == right_binding && !contextual_escape {
                        conflicts.push((left.action, right.action, left_binding));
                    }
                }
            }
        }
    }
    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_actions_are_namespaced_and_bound_in_the_app() {
        for action in ShortcutAction::REQUIRED_APP_ACTIONS {
            let spec = shortcut_spec(action);
            assert!(spec.action.id().starts_with("app."));
            assert!(!spec.app_bindings.is_empty(), "{} is unbound", action.id());
        }
    }

    #[test]
    fn effective_app_bindings_have_no_unintentional_conflicts() {
        assert!(binding_conflicts(ShortcutSurface::App, ShortcutPlatform::MacOs).is_empty());
        assert!(binding_conflicts(ShortcutSurface::App, ShortcutPlatform::WindowsLinux).is_empty());
        assert!(binding_conflicts(ShortcutSurface::Tui, ShortcutPlatform::WindowsLinux).is_empty());
    }

    #[test]
    fn labels_follow_the_host_platform() {
        let binding = shortcut_spec(ShortcutAction::CommandPalette).app_bindings[0];
        assert_eq!(
            binding
                .effective(ShortcutPlatform::MacOs)
                .label(ShortcutPlatform::MacOs),
            "⇧⌘P"
        );
        assert_eq!(
            binding
                .effective(ShortcutPlatform::WindowsLinux)
                .label(ShortcutPlatform::WindowsLinux),
            "Ctrl+Shift+P"
        );
    }

    #[test]
    fn editable_targets_allow_tool_view_and_safe_escape_without_new_chat() {
        let editable = ShortcutContext {
            editable: true,
            surface_open: false,
            run_active: false,
        };
        assert_eq!(
            resolve_shortcut(
                ShortcutSurface::App,
                ShortcutPlatform::WindowsLinux,
                editable,
                EffectiveBinding {
                    key: "n",
                    control: true,
                    meta: false,
                    alt: false,
                    shift: false,
                },
            ),
            None
        );
        assert_eq!(
            resolve_shortcut(
                ShortcutSurface::App,
                ShortcutPlatform::WindowsLinux,
                editable,
                EffectiveBinding {
                    key: "o",
                    control: true,
                    meta: false,
                    alt: false,
                    shift: false,
                },
            ),
            Some(ShortcutAction::ToggleTools)
        );
        assert_eq!(
            resolve_shortcut(
                ShortcutSurface::App,
                ShortcutPlatform::WindowsLinux,
                ShortcutContext {
                    run_active: true,
                    ..editable
                },
                EffectiveBinding {
                    key: "Escape",
                    control: false,
                    meta: false,
                    alt: false,
                    shift: false,
                },
            ),
            Some(ShortcutAction::RunStop)
        );
    }

    #[test]
    fn tui_sidebar_has_a_real_control_b_binding_on_both_platforms() {
        for platform in [ShortcutPlatform::MacOs, ShortcutPlatform::WindowsLinux] {
            assert_eq!(
                resolve_shortcut(
                    ShortcutSurface::Tui,
                    platform,
                    ShortcutContext::default(),
                    EffectiveBinding {
                        key: "b",
                        control: true,
                        meta: false,
                        alt: false,
                        shift: false,
                    },
                ),
                Some(ShortcutAction::ToggleSidebar)
            );
            assert_eq!(
                resolve_shortcut(
                    ShortcutSurface::Tui,
                    platform,
                    ShortcutContext::default(),
                    EffectiveBinding {
                        key: "b",
                        control: false,
                        meta: false,
                        alt: false,
                        shift: false,
                    },
                ),
                None
            );
        }
    }

    #[test]
    fn tui_model_uses_f4_and_leaves_control_h_l_for_navigation() {
        for platform in [ShortcutPlatform::MacOs, ShortcutPlatform::WindowsLinux] {
            assert_eq!(
                resolve_shortcut(
                    ShortcutSurface::Tui,
                    platform,
                    ShortcutContext::default(),
                    EffectiveBinding {
                        key: "F4",
                        control: false,
                        meta: false,
                        alt: false,
                        shift: false,
                    },
                ),
                Some(ShortcutAction::SelectModel)
            );
            for key in ["h", "l"] {
                assert_eq!(
                    resolve_shortcut(
                        ShortcutSurface::Tui,
                        platform,
                        ShortcutContext::default(),
                        EffectiveBinding {
                            key,
                            control: true,
                            meta: false,
                            alt: false,
                            shift: false,
                        },
                    ),
                    None
                );
            }
        }
        assert_eq!(
            shortcut_spec(ShortcutAction::SelectModel)
                .primary_label(ShortcutSurface::App, ShortcutPlatform::WindowsLinux)
                .as_deref(),
            Some("Ctrl+Shift+M")
        );
    }

    #[test]
    fn escape_closes_the_top_surface_before_stopping_a_run() {
        let action = resolve_shortcut(
            ShortcutSurface::App,
            ShortcutPlatform::WindowsLinux,
            ShortcutContext {
                editable: false,
                surface_open: true,
                run_active: true,
            },
            EffectiveBinding {
                key: "Escape",
                control: false,
                meta: false,
                alt: false,
                shift: false,
            },
        );
        assert_eq!(action, Some(ShortcutAction::SurfaceClose));
    }
}
