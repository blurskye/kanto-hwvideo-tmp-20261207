//! Settings metadata only. Feature owners implement and authorize operations.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SettingsTab {
    App,
    Appearance,
    Notifications,
    Shortcuts,
    QuotaUsage,
    Providers,
    PoolsModels,
    ModelOverrides,
    Serving,
    Agents,
    Bots,
    Prompts,
    Memory,
    MediaVoice,
    Tools,
    EditorTerminal,
    Browser,
    ExtensionsMcp,
    Skills,
    Connectors,
    Hooks,
    Schedules,
    Machines,
    Projects,
    Devices,
    Secrets,
    NetworkProxies,
    Storage,
    BackupImport,
    Diagnostics,
    AboutUpdates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsScope {
    Device,
    Machine,
    Project,
    DeviceAndMachine,
}
pub(crate) struct Destination {
    pub(crate) tab: SettingsTab,
    pub(crate) title: &'static str,
    pub(crate) slug: &'static str,
    pub(crate) icon: &'static str,
    pub(crate) scope: SettingsScope,
    /// Control names, not hidden credential values or a second command palette.
    pub(crate) controls: &'static str,
}
pub(crate) struct SettingsGroup {
    pub(crate) title: &'static str,
    pub(crate) destinations: &'static [Destination],
}
use SettingsScope::{Device, DeviceAndMachine, Machine, Project};
use SettingsTab::*;
pub(crate) const GROUPS: &[SettingsGroup] = &[
    SettingsGroup { title: "App", destinations: &[
        Destination { tab: App, title: "General", slug: "app", icon: "settings", scope: Device, controls: "device name picture avatar profile startup default machine background developer response stats context sound chime machines confirm delete chat input transcript tool calls reasoning send newline composer bottom paste attachment" },
        Destination { tab: Appearance, title: "Appearance", slug: "appearance", icon: "panel", scope: Device, controls: "theme themes color scheme system light dark contrast interface scale code size font typography monospace word wrap reduced motion density layout chat width" },
        Destination { tab: Notifications, title: "Notifications", slug: "notifications", icon: "bell", scope: Device, controls: "completion approval question failure schedule low quota exhaustion expiring resets permission quiet hours background delivery" },
        Destination { tab: Shortcuts, title: "Shortcuts", slug: "shortcuts", icon: "keyboard", scope: Device, controls: "search actions custom keymap bindings conflicts reset import export hotkeys" },
    ] },
    SettingsGroup { title: "AI", destinations: &[
        Destination { tab: Providers, title: "Providers", slug: "providers", icon: "plug", scope: Machine, controls: "add connection provider account oauth api key credentials reconnect pause resume label remove user agent endpoint memberships" },
        Destination { tab: PoolsModels, title: "Models", slug: "pools-models", icon: "layers", scope: Machine, controls: "pool slug route account catalog model defaults reasoning effort failover" },
        Destination { tab: ModelOverrides, title: "Model overrides", slug: "model-overrides", icon: "code", scope: Machine, controls: "per model system prompt override tool style lean codemode code mode exec script guided codemode pi scripts reasoning effort context limit provider" },
        Destination { tab: Serving, title: "Model serving", slug: "serving", icon: "send", scope: Machine, controls: "serve models gateway openrouter proxy http api key endpoint openai compatible connected instance kanto provider share port base url other devices" },
        Destination { tab: Agents, title: "Agents", slug: "agents", icon: "agent", scope: Machine, controls: "create duplicate delete name instructions prompt custom delegation subagents profile harness tools limits model pool effort save discard" },
        Destination { tab: Bots, title: "Bots", slug: "bots", icon: "messages", scope: Machine, controls: "bot defaults project copies copy worktree plain copy engine sandbox container virtual machine remote projects live copy secrets approvals connections telegram discord slack new bot" },
        Destination { tab: Prompts, title: "Prompts", slug: "prompts", icon: "prompt", scope: Machine, controls: "prompt library system prompt reminder prompt stack instructions every agent bot fill-ins linked copy new prompt" },
        Destination { tab: Memory, title: "Memory", slug: "memory", icon: "brain", scope: Machine, controls: "memory md folder memory agent embeddings learn recall forget" },
        Destination { tab: MediaVoice, title: "Media & voice", slug: "media-voice", icon: "image", scope: Machine, controls: "image video transcription speech realtime pool models acquisition privacy devices voices languages native support" },
        Destination { tab: QuotaUsage, title: "Usage", slug: "quota-usage", icon: "chart", scope: Machine, controls: "overview accounts reports requests statistics trends tokens cost latency first token time reset benefit capacity freshness filters" },
    ] },
    SettingsGroup { title: "Tools", destinations: &[
        Destination { tab: Tools, title: "Tools & permissions", slug: "tools", icon: "wrench", scope: Project, controls: "builtin provider tools approval policy enabled granted scope path program network sandbox enforcement binding pool pinned account connect" },
        Destination { tab: ExtensionsMcp, title: "Extensions & MCP", slug: "extensions", icon: "puzzle", scope: Project, controls: "installed plugins instruction bundles mcp directory search add import configure enable disable permissions secrets version update uninstall discovery failures" },
        Destination { tab: Skills, title: "Skills", slug: "skills", icon: "book", scope: Project, controls: "skill SKILL.md agent skills install git url repository folder preview files personal project copy move update remove on off" },
        Destination { tab: Connectors, title: "Connectors", slug: "connectors", icon: "chat", scope: Machine, controls: "discord telegram slack external service bot identity destination sender grants action access activity pause reconnect disconnect credentials" },
        Destination { tab: Hooks, title: "Hooks", slug: "hooks", icon: "bolt", scope: Project, controls: "event trigger scripts checks notifications scope filters action permissions timeout order failure policy activity test disabled import" },
        Destination { tab: EditorTerminal, title: "Editor & terminal", slug: "editor-terminal", icon: "terminal", scope: Project, controls: "plain manual vim editor choice command KANTO_EDITOR shell keymap language servers formatter diagnostics lifecycle" },
        Destination { tab: Browser, title: "Browser", slug: "browser", icon: "window", scope: Machine, controls: "web agent browser access profiles add profile default profile agent profile" },
    ] },
    SettingsGroup { title: "Machine", destinations: &[
        Destination { tab: Machines, title: "Machines", slug: "machines", icon: "monitor", scope: Machine, controls: "local hosting paired runtime picker status default pair connect disconnect rename machine draft uploads paired devices revoke ticket access network proxy proxies" },
        Destination { tab: Projects, title: "Projects", slug: "projects", icon: "folder", scope: Machine, controls: "project folder path name label bot copy worktree plain copy copies made as" },
        Destination { tab: Secrets, title: "Secrets", slug: "secrets", icon: "key", scope: Project, controls: "metadata named secret provider connector mcp service tool hook environment add replace revoke delete expiry consumer reference write only protected" },
    ] },
    SettingsGroup { title: "Data & updates", destinations: &[
        Destination { tab: Storage, title: "Storage", slug: "storage", icon: "database", scope: Machine, controls: "sqlite local files size attachments saved caches retention cleanup preview vector service" },
        Destination { tab: BackupImport, title: "Import & export", slug: "backup-import", icon: "download", scope: Machine, controls: "preview data configuration export import collision drafts protected secret backup restore verification recovery" },
        Destination { tab: AboutUpdates, title: "About", slug: "about-updates", icon: "info", scope: DeviceAndMachine, controls: "installed daemon frontend version build update policy check install restart licences licenses diagnostics health report logs" },
    ] },
];
/// Sections drawn inside another one: paired devices and network & proxies on
/// Machines, diagnostics on About. Schedules live in the app, not here. Their
/// links still open them, but the index never lists them.
const FOLDED: &[Destination] = &[
    Destination {
        tab: Schedules,
        title: "Schedules",
        slug: "schedules",
        icon: "calendar",
        scope: Machine,
        controls: "",
    },
    Destination {
        tab: Devices,
        title: "Paired devices",
        slug: "devices",
        icon: "users",
        scope: Machine,
        controls: "",
    },
    Destination {
        tab: NetworkProxies,
        title: "Network & proxies",
        slug: "network-proxies",
        icon: "network",
        scope: Machine,
        controls: "",
    },
    Destination {
        tab: Diagnostics,
        title: "Diagnostics",
        slug: "diagnostics",
        icon: "info",
        scope: DeviceAndMachine,
        controls: "",
    },
];
fn destinations() -> impl Iterator<Item = &'static Destination> {
    GROUPS
        .iter()
        .flat_map(|group| group.destinations)
        .chain(FOLDED)
}
impl SettingsTab {
    /// Every section, listed ones first.
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        destinations().map(|d| d.tab)
    }
    /// Sections whose list items open as their own page on the phone.
    pub(crate) fn opens_items(self) -> bool {
        matches!(self, Self::Bots | Self::Projects | Self::ModelOverrides)
    }
    /// Whether the index lists this section.
    pub(crate) fn listed(self) -> bool {
        !FOLDED.iter().any(|d| d.tab == self)
    }
    pub(crate) fn metadata(self) -> &'static Destination {
        destinations()
            .find(|d| d.tab == self)
            .expect("every Settings destination has metadata")
    }
    pub(crate) fn scope(self, compact: bool) -> SettingsScope {
        if self == Self::Skills && !compact {
            Machine
        } else {
            self.metadata().scope
        }
    }
    pub(crate) fn title(self) -> &'static str {
        self.metadata().title
    }
    pub(crate) fn slug(self) -> &'static str {
        self.metadata().slug
    }
    /// The phone's section for a link. A desktop page link opens its first section.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        if value.is_empty() {
            return Some(Self::App);
        }
        Self::all().find(|tab| tab.slug() == value).or_else(|| {
            // The phone keeps its chat choices on its General section.
            let page = DesktopPage::from_slug(value)?;
            page.sections().first().copied().or(match page {
                DesktopPage::Chat => Some(Self::App),
                _ => None,
            })
        })
    }
}

pub(crate) fn matches(query: &str, destination: &Destination) -> bool {
    let haystack = format!("{} {}", destination.title, destination.controls).to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

/// Desktop settings pages. The wide layout groups the phone's sections into
/// fewer pages; each page lists the sections it holds, so a link to any
/// section opens the page that shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DesktopPage {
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
    Memory,
    Media,
    Usage,
    Tools,
    Extensions,
    Skills,
    Connectors,
    Hooks,
    EditorTerminal,
    Browser,
    Machines,
    Projects,
    Secrets,
    Data,
}

pub(crate) struct DesktopEntry {
    pub(crate) page: DesktopPage,
    pub(crate) slug: &'static str,
    pub(crate) title: &'static str,
    pub(crate) icon: &'static str,
    /// Machine pages show the machine switcher; App pages always use this device.
    pub(crate) machine: bool,
    /// Phone sections this page shows, in order.
    pub(crate) sections: &'static [SettingsTab],
    /// Search words besides the title and the sections' own words.
    pub(crate) keywords: &'static str,
}

pub(crate) struct DesktopGroup {
    pub(crate) label: &'static str,
    pub(crate) pages: &'static [DesktopEntry],
}

const fn entry(
    page: DesktopPage,
    slug: &'static str,
    title: &'static str,
    icon: &'static str,
    machine: bool,
    sections: &'static [SettingsTab],
    keywords: &'static str,
) -> DesktopEntry {
    DesktopEntry {
        page,
        slug,
        title,
        icon,
        machine,
        sections,
        keywords,
    }
}

pub(crate) const DESKTOP_GROUPS: &[DesktopGroup] = &[
    DesktopGroup { label: "App", pages: &[
        entry(DesktopPage::General, "general", "General", "settings", false, &[App], "your name startup machine open with access developer response stats context confirm delete device"),
        entry(DesktopPage::Chat, "chat", "Chat", "chat", false, &[], "send enter paste attachments copy buttons composer bottom motion tool calls thinking reasoning codemode script transcript"),
        entry(DesktopPage::Appearance, "appearance", "Appearance", "panel", false, &[Appearance], ""),
        entry(DesktopPage::Notifications, "notifications", "Notifications", "bell", false, &[Notifications], ""),
        entry(DesktopPage::Shortcuts, "shortcuts", "Shortcuts", "keyboard", false, &[Shortcuts], ""),
    ] },
    DesktopGroup { label: "AI", pages: &[
        entry(DesktopPage::Providers, "providers", "Providers", "plug", true, &[Providers], ""),
        entry(DesktopPage::Models, "models", "Models", "layers", true, &[PoolsModels, ModelOverrides, Serving], ""),
        entry(DesktopPage::Agents, "agents", "Agents", "agent", true, &[Agents], ""),
        entry(DesktopPage::Bots, "bots", "Bots", "messages", true, &[Bots], ""),
        entry(DesktopPage::Prompts, "prompts", "Prompts", "prompt", true, &[Prompts], ""),
        entry(DesktopPage::Memory, "memory", "Memory", "brain", true, &[Memory], ""),
        entry(DesktopPage::Media, "media", "Media & voice", "image", true, &[MediaVoice], ""),
        entry(DesktopPage::Usage, "usage", "Usage", "chart", true, &[QuotaUsage], ""),
    ] },
    DesktopGroup { label: "Tools", pages: &[
        entry(DesktopPage::Tools, "tools", "Tools & permissions", "wrench", true, &[Tools], ""),
        entry(DesktopPage::Extensions, "extensions", "Extensions & MCP", "puzzle", true, &[ExtensionsMcp], ""),
        entry(DesktopPage::Skills, "skills", "Skills", "book", true, &[Skills], ""),
        entry(DesktopPage::Connectors, "connectors", "Connectors", "chat", true, &[Connectors], ""),
        entry(DesktopPage::Hooks, "hooks", "Hooks", "bolt", true, &[Hooks], ""),
        entry(DesktopPage::EditorTerminal, "editor-terminal", "Editor & terminal", "terminal", true, &[EditorTerminal], ""),
        entry(DesktopPage::Browser, "browser", "Browser", "window", true, &[Browser], ""),
    ] },
    DesktopGroup { label: "Machine", pages: &[
        entry(DesktopPage::Machines, "machines", "Machines", "monitor", true, &[Machines, NetworkProxies], ""),
        entry(DesktopPage::Projects, "projects", "Projects", "folder", true, &[Projects], ""),
        entry(DesktopPage::Secrets, "secrets", "Secrets", "key", true, &[Secrets], "token api key password credentials"),
    ] },
    DesktopGroup { label: "Data & updates", pages: &[
        entry(DesktopPage::Data, "data", "Data & updates", "database", true, &[Storage, BackupImport, AboutUpdates], ""),
    ] },
];

impl DesktopPage {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        DESKTOP_GROUPS
            .iter()
            .flat_map(|group| group.pages.iter().map(|entry| entry.page))
    }
    pub(crate) fn entry(self) -> &'static DesktopEntry {
        DESKTOP_GROUPS
            .iter()
            .flat_map(|group| group.pages)
            .find(|entry| entry.page == self)
            .expect("every desktop settings page has an entry")
    }
    pub(crate) fn slug(self) -> &'static str {
        self.entry().slug
    }
    pub(crate) fn title(self) -> &'static str {
        self.entry().title
    }
    pub(crate) fn sections(self) -> &'static [SettingsTab] {
        self.entry().sections
    }
    pub(crate) fn from_slug(value: &str) -> Option<Self> {
        Self::all().find(|page| page.slug() == value)
    }
    /// The page that shows a phone section. Machines draws paired devices and
    /// Data & updates draws diagnostics inside another section; Schedules has
    /// no settings page.
    pub(crate) fn holding(tab: SettingsTab) -> Option<Self> {
        match tab {
            SettingsTab::Devices => return Some(Self::Machines),
            SettingsTab::Diagnostics => return Some(Self::Data),
            _ => {}
        }
        Self::all().find(|page| page.sections().contains(&tab))
    }
    /// A desktop slug, or a phone section's slug for the page that holds it.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        if value.is_empty() {
            return Some(Self::General);
        }
        Self::from_slug(value).or_else(|| {
            SettingsTab::all()
                .find(|tab| tab.slug() == value)
                .and_then(Self::holding)
        })
    }
    /// Usage tables need more room than the reading column.
    pub(crate) fn wide(self) -> bool {
        self == Self::Usage
    }
}

pub(crate) fn page_matches(query: &str, entry: &DesktopEntry) -> bool {
    let mut haystack = format!("{} {}", entry.title, entry.keywords);
    for tab in entry.sections {
        let section = tab.metadata();
        haystack.push(' ');
        haystack.push_str(section.title);
        haystack.push(' ');
        haystack.push_str(section.controls);
    }
    words_match(query, &haystack)
}

fn words_match(query: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

/// A row desktop search can find, with the page it sits on. Titles are
/// exactly as the rows show them.
pub(crate) struct DesktopRow {
    pub(crate) title: &'static str,
    pub(crate) page: DesktopPage,
    pub(crate) keywords: &'static str,
}

const fn row(title: &'static str, page: DesktopPage, keywords: &'static str) -> DesktopRow {
    DesktopRow {
        title,
        page,
        keywords,
    }
}

pub(crate) const DESKTOP_ROWS: &[DesktopRow] = &[
    row("Run commands", DesktopPage::Tools, ""),
    row("Edit files", DesktopPage::Tools, ""),
    row("Web search", DesktopPage::Tools, ""),
    row("Subagents", DesktopPage::Tools, ""),
    row("Todo list", DesktopPage::Tools, ""),
    row("MCP and extension tools", DesktopPage::Tools, ""),
    row("Extensions", DesktopPage::Extensions, ""),
    row("MCP servers", DesktopPage::Extensions, "mcp"),
    row("Yours", DesktopPage::Skills, "skills every project just me"),
    row(
        "Install from git URL",
        DesktopPage::Skills,
        "skill repository github clone",
    ),
    row(
        "Install from folder",
        DesktopPage::Skills,
        "skill local path",
    ),
    row("Editor", DesktopPage::EditorTerminal, ""),
    row("Vim keys", DesktopPage::EditorTerminal, ""),
    row("Shell", DesktopPage::EditorTerminal, ""),
    row("Language servers", DesktopPage::EditorTerminal, "lsp"),
    row("Microphone", DesktopPage::Media, "mic input"),
    row("Speaker", DesktopPage::Media, "output audio"),
    row("Read replies aloud", DesktopPage::Media, ""),
    row("Image generation", DesktopPage::Media, ""),
    row("Video generation", DesktopPage::Media, ""),
    row("Transcription", DesktopPage::Media, ""),
    row("Speech", DesktopPage::Media, ""),
    row("Realtime voice", DesktopPage::Media, ""),
    row("Send media to the provider", DesktopPage::Media, ""),
    row("Machines", DesktopPage::Machines, "pair"),
    row("Projects", DesktopPage::Projects, "folder path"),
    row(
        "Copies made as",
        DesktopPage::Projects,
        "bot copy worktree plain",
    ),
    row("Paired devices", DesktopPage::Machines, "phone pair"),
    row(
        "Network & proxies",
        DesktopPage::Machines,
        "proxy http socks per-service",
    ),
    row("Database", DesktopPage::Data, "storage sqlite"),
    row("Files", DesktopPage::Data, ""),
    row("Saved items", DesktopPage::Data, ""),
    row("Attachments", DesktopPage::Data, ""),
    row("Memory index", DesktopPage::Data, ""),
    row("Usage history", DesktopPage::Data, ""),
    row("Export", DesktopPage::Data, ""),
    row("Import", DesktopPage::Data, ""),
    row("Version", DesktopPage::Data, "update"),
    row("Diagnostics", DesktopPage::Data, "logs debug"),
    row("Licenses", DesktopPage::Data, ""),
    row("Add provider", DesktopPage::Providers, ""),
    row("API key", DesktopPage::Providers, "token secret"),
    row("5-hour limit", DesktopPage::Providers, ""),
    row("Weekly limit", DesktopPage::Providers, ""),
    row("Balance", DesktopPage::Providers, ""),
    row("Totals", DesktopPage::Usage, ""),
    row("Breakdown", DesktopPage::Usage, ""),
    row("Activity", DesktopPage::Usage, ""),
    row("Recent requests", DesktopPage::Usage, ""),
    row("Profiles", DesktopPage::Browser, ""),
    row("Agent profile", DesktopPage::Browser, ""),
    row(
        "Agent access",
        DesktopPage::Browser,
        "read only full none grant",
    ),
    row("Templates", DesktopPage::Hooks, ""),
    row("Lint after edits", DesktopPage::Hooks, ""),
    row("Run tests before finishing", DesktopPage::Hooks, ""),
    row("Message me when a run ends", DesktopPage::Hooks, ""),
    row("Add hook", DesktopPage::Hooks, ""),
    row("Import hooks", DesktopPage::Hooks, ""),
    row("Telegram", DesktopPage::Connectors, ""),
    row("Discord", DesktopPage::Connectors, ""),
    row("Slack", DesktopPage::Connectors, ""),
    row(
        "Project copies",
        DesktopPage::Bots,
        "bot defaults worktree plain copy",
    ),
    row("Add bot", DesktopPage::Bots, ""),
    row("Open with", DesktopPage::General, ""),
    row("Startup machine", DesktopPage::General, ""),
    row("Your name", DesktopPage::General, "display name"),
    row(
        "New chats start with",
        DesktopPage::General,
        "access read only workspace write auto-review full access",
    ),
    row("Send with", DesktopPage::Chat, ""),
    row("Paste files as attachments", DesktopPage::Chat, ""),
    row("Composer at the bottom", DesktopPage::Chat, ""),
    row("Response stats", DesktopPage::General, ""),
    row("Show context sent to the model", DesktopPage::General, ""),
    row("Confirm before delete", DesktopPage::General, ""),
    row("Color scheme", DesktopPage::Appearance, ""),
    row("Themes", DesktopPage::Appearance, ""),
    row("Density", DesktopPage::Appearance, "compact spacing"),
    row("Chat width", DesktopPage::Appearance, ""),
    row("Reduce motion", DesktopPage::Appearance, "animation"),
    row("Code font", DesktopPage::Appearance, ""),
    row("Wrap long lines", DesktopPage::Appearance, ""),
    row("Show tool calls", DesktopPage::Chat, ""),
    row(
        "Show thinking",
        DesktopPage::Chat,
        "reasoning thought compressed compact full",
    ),
    row("Show scripts as", DesktopPage::Chat, "codemode script"),
    row("Run finished", DesktopPage::Notifications, ""),
    row("Approval needed", DesktopPage::Notifications, ""),
    row("Run failed", DesktopPage::Notifications, ""),
    row("Quota low", DesktopPage::Notifications, ""),
    row("Scheduled results", DesktopPage::Notifications, "schedule"),
    row(
        "Unused resets expiring",
        DesktopPage::Notifications,
        "quota reset benefits",
    ),
    row("Sound when a chat ends", DesktopPage::Notifications, ""),
    row("Mute on a schedule", DesktopPage::Notifications, ""),
    row("Leader key", DesktopPage::Shortcuts, "keybinding"),
    row("Add keybinding", DesktopPage::Shortcuts, ""),
    row("Default for new chats", DesktopPage::Models, ""),
    row("Pools", DesktopPage::Models, ""),
    row("Add pool", DesktopPage::Models, ""),
    row("All models", DesktopPage::Models, ""),
    row("Codemode", DesktopPage::Models, "scripts quickjs"),
    row(
        "Model prompts",
        DesktopPage::Models,
        "model prompt before after replace system reminder stack",
    ),
    row("Effort", DesktopPage::Models, "reasoning thinking"),
    row("Context limit", DesktopPage::Models, "tokens window"),
    row("Compact at", DesktopPage::Models, ""),
    row(
        "Summary model",
        DesktopPage::Models,
        "compact with compaction summary cheaper faster model",
    ),
    row(
        "Compacted by",
        DesktopPage::Models,
        "compaction compact provider server side summary kanto",
    ),
    row(
        "Summary prompt",
        DesktopPage::Models,
        "compaction prompt compact summary instructions",
    ),
    row(
        "Serve to other apps",
        DesktopPage::Models,
        "openai server endpoint",
    ),
    row("Allow other devices", DesktopPage::Models, ""),
    row("Port", DesktopPage::Models, ""),
    row("Base URL", DesktopPage::Models, ""),
    row("API keys", DesktopPage::Models, ""),
    row("Add key", DesktopPage::Models, ""),
    row("Add agent", DesktopPage::Agents, ""),
    row("Re-read a file", DesktopPage::Agents, ""),
    row("New prompt", DesktopPage::Prompts, ""),
    row(
        "How agents remember",
        DesktopPage::Memory,
        "memory remember mode",
    ),
    row(
        "Memory folder",
        DesktopPage::Memory,
        "memory md file folder notes claude",
    ),
    row(
        "Memory agent",
        DesktopPage::Memory,
        "memory auto learn background brief recall model",
    ),
    row(
        "Embeddings",
        DesktopPage::Memory,
        "memory embeddings embedding model search meaning qdrant vector",
    ),
    row(
        "What it knows",
        DesktopPage::Memory,
        "memory facts learned forget delete search ask tree",
    ),
];

/// Rows whose title and words hold every word of the query, at most twelve.
pub(crate) fn row_hits(query: &str) -> Vec<&'static DesktopRow> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    DESKTOP_ROWS
        .iter()
        .filter(|row| words_match(query, &format!("{} {}", row.title, row.keywords)))
        .take(12)
        .collect()
}
