//! Settings destinations: the desktop's pages in five groups, and the rows search can find.
//! Titles, icons and search words are the web's desktop catalog.

use crate::icons;

#[cfg(test)]
mod tests;

/// One settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Chat,
    Appearance,
    Notifications,
    Shortcuts,
    Providers,
    Models,
    Agents,
    Bots,
    Prompts,
    Connectors,
    Memory,
    Media,
    Usage,
    Tools,
    Browser,
    Extensions,
    Skills,
    Hooks,
    EditorTerminal,
    Machines,
    Projects,
    Secrets,
    Data,
}

/// A page's place in the navigation.
pub struct Entry {
    pub page: Page,
    pub slug: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    /// Machine pages show the machine switcher; App pages always use this device.
    pub machine: bool,
    /// Search words besides the title.
    pub keywords: &'static str,
}

/// A labelled group of pages in the navigation.
pub struct Group {
    pub label: &'static str,
    pub pages: &'static [Entry],
}

impl Group {
    /// A group that is one page of the same name shows no label.
    pub fn labelled(&self) -> bool {
        self.pages.len() > 1 || self.pages[0].title != self.label
    }
}

const fn entry(
    page: Page,
    slug: &'static str,
    title: &'static str,
    icon: &'static str,
    machine: bool,
    keywords: &'static str,
) -> Entry {
    Entry {
        page,
        slug,
        title,
        icon,
        machine,
        keywords,
    }
}

pub const GROUPS: &[Group] = &[
    Group {
        label: "App",
        pages: &[
            entry(Page::General, "general", "General", icons::KIT_SETTINGS, false,
                "your name startup machine open with access response stats confirm delete"),
            entry(Page::Chat, "chat", "Chat", icons::KIT_CHAT, false,
                "send enter paste attachments copy buttons composer motion tool calls thinking reasoning codemode script transcript"),
            entry(Page::Appearance, "appearance", "Appearance", icons::KIT_PANEL, false,
                "theme system light dark interface scale code size font reduced motion density layout typography"),
            entry(Page::Notifications, "notifications", "Notifications", icons::KIT_BELL, false,
                "completion approval question failure schedule low quota exhaustion expiring resets permission quiet hours background delivery"),
            entry(Page::Shortcuts, "shortcuts", "Shortcuts", icons::KIT_KEYBOARD, false,
                "keyboard shortcuts search actions custom keymap bindings conflicts reset import export hotkeys"),
        ],
    },
    Group {
        label: "AI",
        pages: &[
            entry(Page::Providers, "providers", "Providers", icons::KIT_PLUG, true,
                "providers accounts add connection provider account oauth api key credentials reconnect pause resume label remove user agent endpoint memberships"),
            entry(Page::Models, "models", "Models", icons::KIT_LAYERS, true,
                "pools models pool slug route account catalog model defaults reasoning effort failover per model system prompt override tool style lean codemode code mode exec script guided codemode pi scripts context limit provider model"),
            entry(Page::Agents, "agents", "Agents", icons::KIT_CPU, true,
                "create duplicate delete avatar name instructions prompt custom delegation subagents profile harness tools limits model pool effort save discard"),
            entry(Page::Bots, "bots", "Bots", icons::KIT_MESSAGES, true,
                "bot defaults engine sandbox container virtual machine remote projects live copy secrets approvals"),
            entry(Page::Prompts, "prompts", "Prompts", icons::KIT_PROMPT, true,
                "prompt library shared system reminder linked copy fill ins every agent bot kanto compaction instructions extensions agents.md"),
            entry(Page::Memory, "memory", "Memory", icons::KIT_BRAIN, true,
                "memory md folder memory agent embeddings learn recall forget"),
            entry(Page::Media, "media", "Media & voice", icons::KIT_IMAGE, true,
                "image video transcription speech realtime pool models acquisition privacy devices voices languages native support"),
            entry(Page::Usage, "usage", "Usage", icons::KIT_CHART, true,
                "quota usage overview accounts reports requests statistics trends tokens cost latency first token time reset benefit capacity freshness filters"),
        ],
    },
    Group {
        label: "Tools",
        pages: &[
            entry(Page::Tools, "tools", "Tools & permissions", icons::KIT_WRENCH, true,
                "builtin provider tools approval policy enabled granted scope path program network sandbox enforcement binding pool pinned account connect"),
            entry(Page::Extensions, "extensions", "Extensions & MCP", icons::KIT_PUZZLE, true,
                "installed plugins instruction bundles mcp directory search add import configure enable disable permissions secrets version update uninstall discovery failures"),
            entry(Page::Skills, "skills", "Skills", icons::KIT_BOOK, true,
                "skill SKILL.md agent skills install git url repository folder preview files personal project copy move update remove on off"),
            entry(Page::Connectors, "connectors", "Connectors", icons::KIT_CHAT, true,
                "discord telegram slack external service bot identity destination sender grants action access activity pause reconnect disconnect credentials"),
            entry(Page::Hooks, "hooks", "Hooks", icons::KIT_BOLT, true,
                "event trigger scripts checks notifications scope filters action permissions timeout order failure policy activity test disabled import"),
            entry(Page::EditorTerminal, "editor-terminal", "Editor & terminal", icons::KIT_TERMINAL, true,
                "plain manual vim editor choice command KANTO_EDITOR shell keymap language servers formatter diagnostics lifecycle"),
            entry(Page::Browser, "browser", "Browser", icons::KIT_WINDOW, true,
                "web agent browser access profiles cookies incognito open links search engine preview trackers recordings frame rate key presses passwords logins sign in autofill"),
        ],
    },
    Group {
        label: "Machine",
        pages: &[
            entry(Page::Machines, "machines", "Machines", icons::KIT_MONITOR, true,
                "local hosting paired runtime picker status default pair connect disconnect rename machine draft uploads paired devices revoke ticket access"),
            entry(Page::Projects, "projects", "Projects", icons::KIT_FOLDER, true,
                "project folder path label"),
            entry(Page::Secrets, "secrets", "Secrets", icons::KIT_KEY, true,
                "token api key password credentials metadata named secret provider connector mcp service tool hook environment add replace revoke delete expiry consumer reference write only protected"),
        ],
    },
    Group {
        label: "Data & updates",
        pages: &[entry(Page::Data, "data", "Data & updates", icons::KIT_DATABASE, true,
            "storage data sqlite database local files size attachments saved caches retention cleanup preview vector service import export collision drafts protected secret backup restore verification recovery diagnostics connection runtime provider status redacted logs permissions capability metadata refresh billable test about updates installed daemon frontend version build update policy check install restart licences licenses")],
    },
];

impl Page {
    /// Every page, in navigation order.
    pub fn all() -> impl Iterator<Item = Self> {
        GROUPS
            .iter()
            .flat_map(|group| group.pages.iter().map(|entry| entry.page))
    }

    pub fn entry(self) -> &'static Entry {
        GROUPS
            .iter()
            .flat_map(|group| group.pages)
            .find(|entry| entry.page == self)
            .expect("every settings page has an entry")
    }

    /// The page's title, as the navigation and its header show it.
    pub fn title(self) -> &'static str {
        self.entry().title
    }

    /// The icon the navigation shows beside the title.
    pub fn icon(self) -> &'static str {
        self.entry().icon
    }

    /// A stable id for the page's navigation row.
    pub fn slug(self) -> &'static str {
        self.entry().slug
    }

    pub fn from_slug(value: &str) -> Option<Self> {
        Self::all().find(|page| page.slug() == value)
    }

    /// Machine pages follow the chosen machine; App pages always use this device.
    pub fn machine(self) -> bool {
        self.entry().machine
    }

    /// Whether every word of the query is in the page's title or its search words.
    pub fn matches(self, query: &str) -> bool {
        let entry = self.entry();
        words_match(query, &format!("{} {}", entry.title, entry.keywords))
    }
}

fn words_match(query: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

/// Search terms that lead to a page, not separately openable rows.
pub struct Row {
    pub title: &'static str,
    pub page: Page,
    pub keywords: &'static str,
}

const fn row(title: &'static str, page: Page, keywords: &'static str) -> Row {
    Row {
        title,
        page,
        keywords,
    }
}

pub const ROWS: &[Row] = &[
    row("Run commands", Page::Tools, ""),
    row("Edit files", Page::Tools, ""),
    row("Web search", Page::Tools, ""),
    row("Subagents", Page::Tools, ""),
    row("To-dos", Page::Tools, ""),
    row("Tool rules", Page::Tools, ""),
    row("Extensions", Page::Extensions, ""),
    row("MCP servers", Page::Extensions, "mcp"),
    row(
        "Install from git URL",
        Page::Skills,
        "skill repository github clone",
    ),
    row("Install from folder", Page::Skills, "skill local path"),
    row("Editor", Page::EditorTerminal, ""),
    row("Vim keys", Page::EditorTerminal, ""),
    row("Shell", Page::EditorTerminal, ""),
    row("Language servers", Page::EditorTerminal, "lsp"),
    row("Microphone", Page::Media, "mic input"),
    row("Speaker", Page::Media, "output audio"),
    row("Read replies aloud", Page::Media, ""),
    row("Image generation", Page::Media, ""),
    row("Video generation", Page::Media, ""),
    row("Transcription", Page::Media, ""),
    row("Speech", Page::Media, ""),
    row("Realtime voice", Page::Media, ""),
    row("Send media to the provider", Page::Media, ""),
    row("Machines", Page::Machines, "pair"),
    row("Projects", Page::Projects, "folder path"),
    row("Paired devices", Page::Machines, "phone pair"),
    row("Profiles", Page::Browser, "add profile"),
    row("Agent profile", Page::Browser, "browser access"),
    row("Default profile", Page::Browser, "make default"),
    row("Database", Page::Data, "storage sqlite"),
    row("Files", Page::Data, ""),
    row("Saved items", Page::Data, ""),
    row("Attachments", Page::Data, ""),
    row("Memory index", Page::Data, ""),
    row("Usage history", Page::Data, ""),
    row("Export", Page::Data, ""),
    row("Import", Page::Data, ""),
    row("Version", Page::Data, "update"),
    row("Copy diagnostics", Page::Data, "logs debug report bug"),
    row("Licenses", Page::Data, ""),
    row("Add provider", Page::Providers, ""),
    row("API key", Page::Providers, "token secret"),
    row("5-hour limit", Page::Providers, ""),
    row("Weekly limit", Page::Providers, ""),
    row("Balance", Page::Providers, ""),
    row("Filters", Page::Usage, "account model project agent result"),
    row("Totals", Page::Usage, ""),
    row("Breakdown", Page::Usage, ""),
    row("Activity", Page::Usage, ""),
    row("Recent requests", Page::Usage, ""),
    row("Templates", Page::Hooks, ""),
    row("Lint after edits", Page::Hooks, ""),
    row("Run tests before finishing", Page::Hooks, ""),
    row("Message me when a run ends", Page::Hooks, ""),
    row("Add hook", Page::Hooks, ""),
    row("Import hooks", Page::Hooks, ""),
    row("Telegram", Page::Connectors, ""),
    row("Discord", Page::Connectors, ""),
    row("Slack", Page::Connectors, ""),
    row("Open with", Page::General, ""),
    row("Startup machine", Page::General, ""),
    row("Your name", Page::General, "display name"),
    row(
        "New chats start with",
        Page::General,
        "access read only workspace write unrestricted",
    ),
    row("Send with", Page::Chat, ""),
    row(super::chat_input::PASTE_FILES, Page::Chat, ""),
    row("Response stats", Page::General, ""),
    row("Confirm before delete", Page::General, ""),
    row("Color scheme", Page::Appearance, ""),
    row("Themes", Page::Appearance, ""),
    row("Diff colors", Page::Appearance, ""),
    row("Chat background", Page::Appearance, ""),
    row("Background effect", Page::Appearance, ""),
    row("Density", Page::Appearance, "compact spacing"),
    row("Chat width", Page::Appearance, ""),
    row("Reduce motion", Page::Appearance, "animation"),
    row("Code font", Page::Appearance, ""),
    row("Wrap long lines", Page::Appearance, ""),
    row("Show tool calls", Page::Chat, "compact minimal full"),
    row(
        super::chat_input::THINKING,
        Page::Chat,
        "reasoning thought compact minimal full",
    ),
    row("Show scripts as", Page::Chat, "codemode script tools"),
    row("Run finished", Page::Notifications, ""),
    row("Approval needed", Page::Notifications, ""),
    row("Run failed", Page::Notifications, ""),
    row("Quota low", Page::Notifications, ""),
    row("Scheduled results", Page::Notifications, "schedule"),
    row(
        "Unused resets expiring",
        Page::Notifications,
        "quota reset benefits",
    ),
    row("Mute on a schedule", Page::Notifications, ""),
    row("Add keybinding", Page::Shortcuts, ""),
    row("New chats start with", Page::Models, ""),
    row("Pools", Page::Models, ""),
    row("Add pool", Page::Models, ""),
    row("All models", Page::Models, "scripts quickjs codemode"),
    row("Search models", Page::Models, "overrides"),
    row("Add agent", Page::Agents, ""),
    row("Reminder file", Page::Agents, ""),
    row("Prompt library", Page::Prompts, ""),
    row("New prompt", Page::Prompts, ""),
    row("Kanto compaction prompt", Page::Prompts, ""),
    row("Instructions from extensions", Page::Prompts, ""),
    row("Reminder prompt", Page::Prompts, "every turns"),
    row("How agents remember", Page::Memory, "memory remember mode"),
    row(
        "Memory folder",
        Page::Memory,
        "memory md file folder notes claude",
    ),
    row(
        "Memory agent",
        Page::Memory,
        "memory auto learn background brief recall model",
    ),
    row(
        "Embeddings",
        Page::Memory,
        "memory embeddings embedding model search meaning qdrant vector",
    ),
    row(
        "What it knows",
        Page::Memory,
        "memory facts learned forget delete search ask tree",
    ),
];

pub(super) fn hits(query: &str) -> Vec<Page> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    Page::all()
        .filter(|page| page.matches(query) || matching_row(*page, query).is_some())
        .take(12)
        .collect()
}

pub(super) fn matching_row(page: Page, query: &str) -> Option<&'static str> {
    ROWS.iter()
        .filter(|row| row.page == page)
        .filter(|row| {
            row.title != super::chat_input::PASTE_FILES
                || crate::composer::clipboard_files::available()
        })
        .find(|row| words_match(query, &format!("{} {}", row.title, row.keywords)))
        .map(|row| row.title)
}
