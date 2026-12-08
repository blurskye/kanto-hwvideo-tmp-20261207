//! The palette, slash picker and shortcut reference are views of one catalog.
//! Registry shape inspired by OpenCode's component/dialog-command.tsx (MIT).

use super::{Choice, PaletteAction, PickerContext, PickerKind, UiIntent, WorkbenchSection};
use kanto_frontend_shared::commands::{
    shortcuts::{shortcut_spec, ShortcutAction, ShortcutSurface},
    slash,
};

struct Command {
    name: &'static str,
    group: &'static str,
    detail: &'static str,
    key: &'static str,
    slash: Option<&'static str>,
    shortcut: Option<ShortcutAction>,
    requires: Option<ShortcutAction>,
    palette: Option<PaletteAction>,
}

macro_rules! shortcut {
    ($action:ident, $name:literal, $group:literal, $detail:literal, $key:literal, $slash:expr, $pick:expr) => {
        Command {
            name: $name,
            group: $group,
            detail: $detail,
            key: $key,
            slash: $slash,
            shortcut: Some(ShortcutAction::$action),
            requires: None,
            palette: $pick,
        }
    };
}

macro_rules! local {
    ($name:literal, $group:literal, $detail:literal, $key:literal, $slash:expr, $pick:expr) => {
        Command {
            name: $name,
            group: $group,
            detail: $detail,
            key: $key,
            slash: $slash,
            shortcut: None,
            requires: None,
            palette: $pick,
        }
    };
}

const fn picker(kind: PickerKind) -> Option<PaletteAction> {
    Some(PaletteAction::Intent(UiIntent::OpenPicker(kind)))
}
const fn workspace(section: WorkbenchSection) -> Option<PaletteAction> {
    Some(PaletteAction::Intent(UiIntent::OpenWorkbench(section)))
}

use PaletteAction::{Intent, Shortcut};
use ShortcutAction::*;

const COMMANDS: &[Command] = &[
    shortcut!(
        SelectModel,
        "Choose model",
        "Model",
        "",
        "",
        Some("/models"),
        picker(PickerKind::Models)
    ),
    shortcut!(
        SelectMainAgent,
        "Choose Main agent",
        "Model",
        "Open the enabled Main agent picker",
        "",
        Some("/agents"),
        picker(PickerKind::Agents)
    ),
    shortcut!(
        SelectThinking,
        "Choose thinking",
        "Model",
        "",
        "",
        Some("/effort"),
        picker(PickerKind::Effort)
    ),
    local!(
        "Access",
        "Model",
        "Choose access for the next message",
        "",
        Some("/access"),
        picker(PickerKind::Access)
    ),
    shortcut!(
        CommandPalette,
        "All commands",
        "General",
        "",
        "Ctrl+K or Ctrl+P",
        Some("/commands"),
        None
    ),
    shortcut!(
        NewChat,
        "New chat",
        "General",
        "",
        "",
        Some("/new"),
        Some(Intent(UiIntent::NewDraft))
    ),
    shortcut!(
        ToggleSidebar,
        "Sidebar",
        "General",
        "",
        "",
        Some("/sidebar"),
        Some(Shortcut(ToggleSidebar))
    ),
    shortcut!(
        OpenSettings,
        "Settings",
        "General",
        "Open settings",
        "",
        Some("/settings"),
        Some(Shortcut(OpenSettings))
    ),
    shortcut!(
        ShowShortcuts,
        "All shortcuts",
        "General",
        "",
        "Ctrl+/ or ?",
        Some("/help"),
        Some(Shortcut(ShowShortcuts))
    ),
    shortcut!(SurfaceClose, "Close", "Navigation", "", "", None, None),
    shortcut!(
        SearchChats,
        "Search chats",
        "Navigation",
        "",
        "",
        Some("/chats"),
        Some(Shortcut(SearchChats))
    ),
    shortcut!(
        SearchProjects,
        "Search projects",
        "Navigation",
        "",
        "",
        Some("/projects"),
        Some(Shortcut(SearchProjects))
    ),
    local!(
        "Choose project",
        "Navigation",
        "",
        "",
        Some("/project"),
        picker(PickerKind::Projects)
    ),
    local!(
        "Machines",
        "Navigation",
        "This computer and paired machines",
        "Alt+M",
        Some("/remote"),
        picker(PickerKind::Machines)
    ),
    local!(
        "Switch sidebar and composer",
        "Navigation",
        "",
        "F8",
        None,
        None
    ),
    local!(
        "Focus left or right",
        "Navigation",
        "",
        "Ctrl+←/→ or Ctrl+H/L",
        None,
        None
    ),
    local!("Next page", "Navigation", "", "Ctrl+↓", None, None),
    local!("Refresh list", "Navigation", "", "F5", None, None),
    local!("Back", "Navigation", "", "Ctrl+Backspace", None, None),
    shortcut!(
        RunStop,
        "Stop generating",
        "Chat",
        "",
        "Esc or Ctrl+C",
        Some("/stop"),
        Some(Intent(UiIntent::Stop))
    ),
    shortcut!(
        FocusComposer,
        "Focus composer",
        "Chat",
        "",
        "Tab",
        None,
        Some(Shortcut(FocusComposer))
    ),
    local!(
        "Saved",
        "Chat",
        "Browse saved files",
        "",
        Some("/attachments"),
        picker(PickerKind::Attachments)
    ),
    local!(
        "Reopen closed chat",
        "Chat",
        "",
        "Alt+R",
        None,
        Some(Intent(UiIntent::ReopenTab))
    ),
    local!("Switch tabs", "Chat", "", "Ctrl+PgUp/PgDn", None, None),
    local!("Move tabs", "Chat", "", "Ctrl+Alt+PgUp/PgDn", None, None),
    local!("Close tab", "Chat", "", "Alt+W", None, None),
    local!("Allow bot request", "Chat", "", "Alt+A", None, None),
    local!("Deny bot request", "Chat", "", "Alt+D", None, None),
    local!("Complete command", "Chat", "", "Tab", None, None),
    local!("Previous or next prompt", "Chat", "", "↑↓", None, None),
    local!(
        "New tab",
        "Workspace",
        "",
        "",
        None,
        workspace(WorkbenchSection::NewTool)
    ),
    local!(
        "Open files and editor",
        "Workspace",
        "Browse and edit project files",
        "F2",
        Some("/editor"),
        workspace(WorkbenchSection::Editor)
    ),
    local!(
        "Open terminal",
        "Workspace",
        "Terminals in the selected chat's project",
        "",
        Some("/terminal"),
        workspace(WorkbenchSection::Terminal)
    ),
    local!(
        "Open subagents",
        "Workspace",
        "Watch this chat's subagents",
        "",
        Some("/subagents"),
        workspace(WorkbenchSection::Subagents)
    ),
    local!(
        "Hide workspace",
        "Workspace",
        "Close this view",
        "",
        None,
        Some(Intent(UiIntent::CloseWorkbench))
    ),
    local!(
        "Switch chat and workspace",
        "Workspace",
        "",
        "F10",
        None,
        None
    ),
    local!(
        "Switch workspace view",
        "Workspace",
        "",
        "Ctrl+Shift+←/→ or Ctrl+Shift+H/L",
        None,
        None
    ),
    local!(
        "Next or previous section",
        "Workspace",
        "",
        "F6 / Shift+F6",
        None,
        None
    ),
    local!(
        "Resize workspace",
        "Workspace",
        "",
        "Ctrl+Shift+PgUp/PgDn",
        None,
        None
    ),
    shortcut!(
        ToggleTools,
        "Cycle tool view",
        "Transcript",
        "",
        "",
        None,
        Some(Shortcut(ToggleTools))
    ),
    shortcut!(
        ToggleReasoning,
        "Toggle reasoning",
        "Transcript",
        "",
        "",
        None,
        Some(Shortcut(ToggleReasoning))
    ),
    shortcut!(
        CopyLastResponse,
        "Copy last response",
        "Transcript",
        "",
        "Ctrl+Shift+C",
        None,
        Some(Shortcut(CopyLastResponse))
    ),
    local!("Focus transcript", "Transcript", "", "F11", None, None),
    local!("Select tool call", "Transcript", "", "↑↓", None, None),
    local!("Expand or collapse", "Transcript", "", "Enter", None, None),
    local!("Copy", "Transcript", "", "c", None, None),
    local!("Show details", "Transcript", "", "i/a/b/n", None, None),
    local!("Scroll", "Transcript", "", "PgUp/PgDn", None, None),
    local!("Jump to latest", "Transcript", "", "End", None, None),
    local!("Extensions & MCP", "Settings", "", "", Some("/mcp"), None).requires(OpenSettings),
    local!("Skills", "Settings", "", "", Some("/skills"), None).requires(OpenSettings),
    local!(
        "Context & memory",
        "Settings",
        "Search saved memories",
        "",
        Some("/memory"),
        None
    )
    .requires(OpenSettings),
    local!(
        "Background jobs",
        "Chat",
        "List or stop them",
        "",
        Some("/jobs"),
        None
    ),
    local!("Plan", "Chat", "", "", Some(slash::COMMANDS[0].name), None),
    local!(
        "Goal",
        "Chat",
        "--forget releases the local lock on an unconfirmed new goal without clearing a saved goal.",
        "",
        Some(slash::COMMANDS[1].name),
        None
    ),
];

impl Command {
    const fn requires(mut self, shortcut: ShortcutAction) -> Self {
        self.requires = Some(shortcut);
        self
    }

    fn enabled(&self, context: &PickerContext) -> bool {
        self.shortcut
            .or(self.requires)
            .is_none_or(|action| context.available_commands.contains(&action))
            && (self.shortcut != Some(RunStop) || context.run_active)
    }

    fn key(&self) -> String {
        if !self.key.is_empty() {
            return self.key.to_owned();
        }
        self.shortcut
            .and_then(|action| {
                shortcut_spec(action)
                    .primary_label(ShortcutSurface::Tui, crate::tui::tui_shortcut_platform())
            })
            .unwrap_or_default()
    }

    fn choice(&self, label: &str, detail: &str, action: Option<PaletteAction>) -> Choice {
        let mut row = Choice::new(label, detail, action);
        row.group = self.group.into();
        row.trailing = self.key();
        let (id, category) = self.shortcut.map_or(("", ""), |shortcut| {
            (shortcut.id(), shortcut_spec(shortcut).category)
        });
        row.search.push_str(
            &format!(" {} {} {} {}", self.group, row.trailing, id, category).to_lowercase(),
        );
        row
    }
}

pub(in crate::tui) fn mounted_shortcuts() -> Vec<ShortcutAction> {
    COMMANDS
        .iter()
        .filter_map(|command| command.shortcut)
        .collect()
}

pub(in crate::tui) fn slash_command(name: &str) -> bool {
    COMMANDS.iter().any(|command| command.slash == Some(name))
}

pub(in crate::tui) fn slash_needs_input(name: &str) -> bool {
    // Unlike /goal, /plan only acts on a supplied request.
    name == slash::COMMANDS[0].name
}

pub(in crate::tui::palette) fn command_choices(context: &PickerContext) -> Vec<Choice> {
    COMMANDS
        .iter()
        .filter(|command| command.enabled(context))
        .filter_map(|command| {
            Some(command.choice(command.name, command.detail, Some(command.palette.clone()?)))
        })
        .collect()
}

pub(in crate::tui::palette) fn slash_choices(
    context: &PickerContext,
    source_revision: u64,
) -> Vec<Choice> {
    let mut rows: Vec<_> = COMMANDS
        .iter()
        .filter(|command| command.enabled(context))
        .filter_map(|command| {
            let name = command.slash?;
            let detail = slash::COMMANDS
                .iter()
                .find(|command| command.name == name)
                .map_or_else(
                    || {
                        if command.detail.is_empty() {
                            command.name
                        } else {
                            command.detail
                        }
                        .to_owned()
                    },
                    |slash| {
                        if name == "/goal" {
                            format!(
                                "[objective | --clear | --forget] · {} {}",
                                command.detail, slash.description
                            )
                        } else {
                            format!("{} · {}", slash.args, slash.description)
                        }
                    },
                );
            let mut row = command.choice(
                name,
                &detail,
                Some(PaletteAction::CompleteSlash {
                    name,
                    source_revision,
                }),
            );
            row.group.clear();
            Some(row)
        })
        .collect();
    // Keep /settings, /plan and /goal in view on short terminals.
    rows.sort_by(|left, right| {
        let priority = |label: &str| match label {
            "/settings" => 0,
            "/plan" => 1,
            "/goal" => 2,
            _ => 3,
        };
        priority(&left.label)
            .cmp(&priority(&right.label))
            .then(left.label.cmp(&right.label))
    });
    rows
}

pub(in crate::tui::palette) fn reference_choices(context: &PickerContext) -> Vec<Choice> {
    let mut rows: Vec<_> = COMMANDS
        .iter()
        .filter(|command| command.enabled(context))
        .filter_map(|command| {
            let detail = if command.slash == Some("/goal") {
                command.detail
            } else {
                ""
            };
            let mut row = command.choice(command.name, detail, None);
            // The reference also shows commands without a key if they can be typed.
            if row.trailing.is_empty() {
                row.trailing = command.slash?.into();
            }
            row.search
                .push_str(&format!(" {} {}", command.detail, row.trailing).to_lowercase());
            Some(row)
        })
        .collect();
    let mut subagents = Choice::new("Next subagent / Main chat", "", None);
    subagents.group = "Chat".into();
    subagents.trailing = "Ctrl+X ↓ / ↑".into();
    subagents.search.push_str(" ctrl+x");
    rows.push(subagents);
    for (label, key) in super::super::super::usage_limit::SHORTCUTS {
        let mut action = Choice::new(label, "", None);
        action.group = "Chat".into();
        action.trailing = format!("Alt+{}", key.to_ascii_uppercase());
        action.search.push_str(&format!(" alt+{key}"));
        rows.push(action);
    }
    rows.sort_by_key(|row| match row.group.as_str() {
        "General" => 0,
        "Navigation" => 1,
        "Chat" => 2,
        "Model" => 3,
        "Transcript" => 4,
        "Workspace" => 5,
        _ => 6,
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_view_comes_from_the_same_enabled_entries() {
        let context = PickerContext {
            available_commands: mounted_shortcuts(),
            ..PickerContext::default()
        };
        let palette = command_choices(&context);
        let slash = slash_choices(&context, 0);
        let shortcuts = reference_choices(&context);
        for command in COMMANDS {
            let enabled = command.enabled(&context);
            assert_eq!(
                palette.iter().any(|row| row.label == command.name),
                enabled && command.palette.is_some()
            );
            assert_eq!(
                slash
                    .iter()
                    .any(|row| Some(row.label.as_str()) == command.slash
                        && row.trailing == command.key()),
                enabled && command.slash.is_some()
            );
            assert_eq!(
                shortcuts
                    .iter()
                    .any(|row| row.label == command.name && row.group == command.group),
                enabled && (!command.key().is_empty() || command.slash.is_some())
            );
        }
    }
}
