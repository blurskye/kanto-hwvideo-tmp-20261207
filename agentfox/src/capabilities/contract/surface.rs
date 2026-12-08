use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum McpTool {
    Act,
    See,
    State,
}

#[derive(Clone, Copy, Debug)]
struct FieldAlias {
    external: &'static str,
    native: &'static str,
}

#[derive(Clone, Copy, Debug)]
struct McpBinding {
    tool: McpTool,
    discriminator: &'static str,
    command: Option<&'static str>,
    aliases: &'static [FieldAlias],
    defaults: &'static [(&'static str, DefaultValue)],
    terminal: Option<McpTerminal>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpTerminal {
    Capabilities,
    CloseAll,
    Skill,
}

const fn binding(tool: McpTool, discriminator: &'static str, command: &'static str) -> McpBinding {
    McpBinding {
        tool,
        discriminator,
        command: Some(command),
        aliases: &[],
        defaults: &[],
        terminal: None,
    }
}
const fn aliased_binding(
    tool: McpTool,
    discriminator: &'static str,
    command: &'static str,
    aliases: &'static [FieldAlias],
) -> McpBinding {
    McpBinding {
        tool,
        discriminator,
        command: Some(command),
        aliases,
        defaults: &[],
        terminal: None,
    }
}
const fn defaulted_binding(
    tool: McpTool,
    discriminator: &'static str,
    command: &'static str,
    defaults: &'static [(&'static str, DefaultValue)],
) -> McpBinding {
    McpBinding {
        tool,
        discriminator,
        command: Some(command),
        aliases: &[],
        defaults,
        terminal: None,
    }
}
const fn terminal_binding(discriminator: &'static str, terminal: McpTerminal) -> McpBinding {
    McpBinding {
        tool: McpTool::State,
        discriminator,
        command: None,
        aliases: &[],
        defaults: &[],
        terminal: Some(terminal),
    }
}

const MCP_BINDINGS: &[McpBinding] = &[
    binding(McpTool::Act, "open", "open"),
    binding(McpTool::Act, "goto", "open"),
    binding(McpTool::Act, "click", "click"),
    binding(McpTool::Act, "fill", "fill"),
    binding(McpTool::Act, "type", "type"),
    binding(McpTool::Act, "press", "press"),
    binding(McpTool::Act, "key", "press"),
    binding(McpTool::Act, "select", "select"),
    binding(McpTool::Act, "hover", "hover"),
    binding(McpTool::Act, "focus", "focus"),
    binding(McpTool::Act, "check", "check"),
    binding(McpTool::Act, "uncheck", "uncheck"),
    binding(McpTool::Act, "scroll", "scroll"),
    binding(McpTool::Act, "eval", "eval"),
    binding(McpTool::Act, "wait", "wait"),
    aliased_binding(
        McpTool::Act,
        "frame",
        "frame",
        &[FieldAlias {
            external: "selector",
            native: "target",
        }],
    ),
    binding(McpTool::Act, "screenshot", "screenshot"),
    binding(McpTool::Act, "capture", "website-scroll-snapshot"),
    binding(McpTool::Act, "pdf", "pdf"),
    binding(McpTool::Act, "set", "set"),
    binding(McpTool::Act, "dom", "dom"),
    binding(McpTool::Act, "upload", "upload"),
    binding(McpTool::Act, "back", "back"),
    binding(McpTool::Act, "forward", "forward"),
    binding(McpTool::Act, "reload", "reload"),
    binding(McpTool::Act, "tab-new", "tab-new"),
    binding(McpTool::Act, "tab-close", "tab-close"),
    binding(McpTool::See, "snapshot", "snapshot"),
    binding(McpTool::See, "inspect", "inspect"),
    binding(McpTool::See, "read", "read"),
    binding(McpTool::See, "get", "get"),
    aliased_binding(
        McpTool::See,
        "find",
        "find",
        &[
            FieldAlias {
                external: "role",
                native: "kind",
            },
            FieldAlias {
                external: "kind",
                native: "kind",
            },
        ],
    ),
    binding(McpTool::State, "tabs", "tab-list"),
    binding(McpTool::State, "new", "tab-new"),
    binding(McpTool::State, "switch", "tab-switch"),
    binding(McpTool::State, "close", "tab-close"),
    defaulted_binding(
        McpTool::State,
        "dialog",
        "dialog",
        &[("action", DefaultValue::String("status"))],
    ),
    defaulted_binding(
        McpTool::State,
        "cookies",
        "cookies",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "storage",
        "storage",
        &[
            ("action", DefaultValue::String("list")),
            ("area", DefaultValue::String("local")),
        ],
    ),
    defaulted_binding(
        McpTool::State,
        "adblock",
        "network",
        &[("action", DefaultValue::String("adblock"))],
    ),
    defaulted_binding(
        McpTool::State,
        "network",
        "network",
        &[("action", DefaultValue::String("status"))],
    ),
    defaulted_binding(
        McpTool::State,
        "console",
        "console",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "errors",
        "errors",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "runtime",
        "runtime",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "download",
        "download",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "clipboard",
        "clipboard",
        &[("action", DefaultValue::String("read"))],
    ),
    defaulted_binding(
        McpTool::State,
        "permissions",
        "permissions",
        &[("action", DefaultValue::String("list"))],
    ),
    defaulted_binding(
        McpTool::State,
        "browsing-data",
        "browsing-data",
        &[("action", DefaultValue::String("clear"))],
    ),
    terminal_binding("capabilities", McpTerminal::Capabilities),
    terminal_binding("skill", McpTerminal::Skill),
    binding(McpTool::State, "session", "session"),
    binding(McpTool::State, "events", "events"),
    binding(McpTool::State, "tab-resource", "tab-resource"),
    binding(McpTool::State, "identity", "identity"),
    binding(McpTool::State, "tab-close", "tab-close"),
    terminal_binding("close-all", McpTerminal::CloseAll),
];

const MCP_TOOL_NAMES: &[&str] = &[
    "browser.act",
    "browser.see",
    "browser.state",
    "browser.run",
    "browser.vision",
    "browser.command",
];

pub const HTTP_COMMAND_ROUTES: &[&str] = &["POST /command", "POST /sessions/:id/commands/:command"];

const COMMAND_HELP: &[CommandHelp] = &[
    CommandHelp { name: "version", action: "show", summary: "Show the CLI package and packaged build identity without starting the daemon.", usage: "agentfox version", arguments: "none; global --json emits structured output", defaults: "package version plus AGENTFOX_BUILD_ID or development", bounds: "local metadata only", classification: "read-only local build identity", example: "agentfox version" },
    CommandHelp { name: "identity", action: "list", summary: "List active and inactive sessions, managed accounts, and known explicit profiles.", usage: "agentfox identity list [--all|--active|--inactive]", arguments: "list optional; one status filter", defaults: "list --all", bounds: "owner-scoped daemon inventory; at most 1024 entries per source; truncation reported", classification: "read-only identity metadata; profile paths may be sensitive", example: "agentfox identity list --all" },
    CommandHelp { name: "daemon", action: "serve", summary: "Run the HTTP daemon and MCP Streamable HTTP endpoint.", usage: "agentfox daemon --host 127.0.0.1 --port 18766", arguments: "--host HOST:string; --port PORT:u16; --api-token TOKEN:string; --state-dir PATH; --request-timeout SECONDS; --idle-timeout SECONDS; --allow-unsafe-network", defaults: "host=127.0.0.1; port=18764/configured; authentication absent only on loopback", bounds: "HTTP JSON body <=1,000,000 bytes; native BiDi admission <=64", classification: "network service; non-loopback binding requires explicit authentication", example: "agentfox daemon --host 127.0.0.1 --port 18766" },
    CommandHelp { name: "mcp", action: "stdio", summary: "Run MCP JSON-RPC over stdin/stdout; HTTP MCP is served by daemon at POST /mcp.", usage: "agentfox mcp", arguments: "no command arguments; daemon configuration selects browser endpoint", defaults: "stdio; negotiated current protocol=2026-07-28", bounds: "one JSON-RPC object per input line; daemon/HTTP request bounds apply", classification: "six-tool MCP surface; browser.command has full native command parity", example: "agentfox mcp" },
    CommandHelp { name: "bidi-render", action: "run", summary: "Launch the engine directly and capture/compare a rendered page.", usage: "agentfox bidi-render /path/to/agentfox-engine/agentfox --url https://example.test --mode native-headless --output /tmp/agentfox-render.png", arguments: "BROWSER:path; --url URL:string required; --mode native-headless|headed|capsule; --output PATH; --compare PATH; --profile DIR", defaults: "browser may come from AGENTFOX_ENGINE_BROWSER; mode=native-headless", bounds: "URL and output are validated; browser message <=64 MiB", classification: "direct inherited-pipe engine diagnostic; output may contain sensitive page pixels", example: "agentfox bidi-render /path/to/agentfox-engine/agentfox --url https://example.test --mode native-headless --output /tmp/agentfox-render.png" },
    CommandHelp { name: "bidi-raw", action: "call", summary: "Send one raw WebDriver BiDi command to a directly launched engine.", usage: "agentfox bidi-raw /path/to/agentfox-engine/agentfox --method session.status --params {}", arguments: "BROWSER:path; --method METHOD:string required; --params JSON_OBJECT required; --profile DIR", defaults: "browser may come from AGENTFOX_ENGINE_BROWSER", bounds: "command/frame <=64 MiB; checked unsigned response ID", classification: "raw privileged escape hatch; no normalized semantics are fabricated", example: "agentfox bidi-raw /path/to/agentfox-engine/agentfox --method session.status --params {}" },
    CommandHelp { name: "bidi-inspect", action: "run", summary: "Run direct bounded native realm inspection.", usage: "agentfox bidi-inspect /path/to/agentfox-engine/agentfox --url https://example.test", arguments: "BROWSER:path; --url URL:string required; --profile DIR; --include-sensitive:boolean", defaults: "sensitive=false; browser may come from AGENTFOX_ENGINE_BROWSER", bounds: "DOM graph <=2,000 nodes and <=8 MiB output", classification: "read-only inspection; page text is sensitive when explicitly requested", example: "agentfox bidi-inspect /path/to/agentfox-engine/agentfox --url https://example.test" },
    CommandHelp { name: "bidi-probe", action: "run", summary: "Probe inherited-pipe identity, profile, cgroup, and listener state.", usage: "agentfox bidi-probe /path/to/agentfox-engine/agentfox --url about:blank --hold-ms 0", arguments: "BROWSER:path; --url URL:string; --profile DIR; --hold-ms INTEGER", defaults: "URL=about:blank; hold=0; browser may come from AGENTFOX_ENGINE_BROWSER", bounds: "hold-ms=0..600000; browser frame <=64 MiB", classification: "direct engine diagnostic; profile and resource metadata may be sensitive", example: "agentfox bidi-probe /path/to/agentfox-engine/agentfox --url about:blank --hold-ms 0" },
    CommandHelp { name: "open", action: "run", summary: "Open the selected session, optionally arming observers before navigation and returning a first snapshot.", usage: "agentfox open [URL] [--observe network,console,errors] [--return-snapshot interactive|full]", arguments: "URL:string optional; --observe comma-separated network|console|errors; --return-snapshot interactive|full", defaults: "without URL, report/open the selected session; no observers or snapshot; session=default", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "navigation; launch/profile options may mutate browser state", example: "agentfox open https://example.test --observe network,console,errors --return-snapshot interactive" },
    CommandHelp { name: "goto", action: "run", summary: "Alias for open with a URL.", usage: "agentfox goto URL [--observe network,console,errors] [--return-snapshot interactive|full]", arguments: "URL:string required for navigation; open observer/snapshot flags", defaults: "same as open", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "navigation alias", example: "agentfox goto https://example.test --return-snapshot interactive" },
    CommandHelp { name: "navigate", action: "run", summary: "Alias for open with a URL.", usage: "agentfox navigate URL [--observe network,console,errors] [--return-snapshot interactive|full]", arguments: "URL:string required for navigation; open observer/snapshot flags", defaults: "same as open", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "navigation alias", example: "agentfox navigate https://example.test --observe network" },
    CommandHelp { name: "back", action: "run", summary: "Navigate the selected tab backward.", usage: "agentfox back", arguments: "none", defaults: "selected session/tab", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "browser-history mutation", example: "agentfox back" },
    CommandHelp { name: "forward", action: "run", summary: "Navigate the selected tab forward.", usage: "agentfox forward", arguments: "none", defaults: "selected session/tab", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "browser-history mutation", example: "agentfox forward" },
    CommandHelp { name: "reload", action: "run", summary: "Reload the selected tab.", usage: "agentfox reload", arguments: "none", defaults: "selected session/tab", bounds: "request <=1 MiB; navigation timeout is daemon-configured", classification: "navigation mutation", example: "agentfox reload" },
    CommandHelp { name: "read", action: "run", summary: "Read page text, or fetch readable text from a supplied URL.", usage: "agentfox read", arguments: "URL:string optional; --raw:boolean; --json:boolean; --timeout INTEGER_MS", defaults: "selected page; raw=false; timeout=25000 ms", bounds: "timeout is an integer; response is daemon bounded", classification: "read-only; returned page content may be sensitive", example: "agentfox read" },
    CommandHelp { name: "click", action: "run", summary: "Click a selector or retained @eN ref using trusted BiDi input.", usage: "agentfox click body", arguments: "SELECTOR:string required; --timeout INTEGER_MS; --new-tab:boolean", defaults: "selected page; default action timeout", bounds: "request <=1 MiB; actor admission <=64", classification: "trusted standard BiDi input", example: "agentfox click body" },
    CommandHelp { name: "dblclick", action: "run", summary: "Double-click a selector or retained ref with trusted input.", usage: "agentfox dblclick body", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB; actor admission <=64", classification: "trusted standard BiDi input", example: "agentfox dblclick body" },
    CommandHelp { name: "fill", action: "run", summary: "Replace an editable target value using trusted input.", usage: "agentfox fill input value", arguments: "SELECTOR:string and TEXT:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "text/request <=1 MiB", classification: "trusted standard BiDi input", example: "agentfox fill input value" },
    CommandHelp { name: "type", action: "run", summary: "Type text into a target using trusted key input.", usage: "agentfox type input value", arguments: "SELECTOR:string and TEXT:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "text/request <=1 MiB", classification: "trusted standard BiDi input", example: "agentfox type input value" },
    CommandHelp { name: "press", action: "run", summary: "Press a named key, optionally at a selector.", usage: "agentfox press Enter", arguments: "KEY:string required; --selector SELECTOR; --timeout INTEGER_MS", defaults: "selected page/active element", bounds: "key/request <=1 MiB", classification: "trusted standard BiDi keyboard input", example: "agentfox press Enter" },
    CommandHelp { name: "key", action: "run", summary: "Alias for press.", usage: "agentfox key Enter", arguments: "KEY:string required; --selector SELECTOR; --timeout INTEGER_MS", defaults: "selected page/active element", bounds: "key/request <=1 MiB", classification: "trusted standard BiDi keyboard input", example: "agentfox key Enter" },
    CommandHelp { name: "keyboard", action: "run", summary: "Type or insert text through the keyboard source.", usage: "agentfox keyboard type value", arguments: "ACTION:type|inserttext and TEXT:string required", defaults: "selected page/active element", bounds: "text/request <=1 MiB", classification: "trusted standard BiDi keyboard input", example: "agentfox keyboard type value" },
    CommandHelp { name: "website-scroll-snapshot", action: "run", summary: "Capture bounded scrolling frames/contact sheets and a manifest.", usage: "agentfox website-scroll-snapshot /tmp/agentfox-capture", arguments: "OUTPUT path optional; --url URL; --output-dir DIR; --initial-wait MS; --viewport WxH; --asset-wait MS; --tail-frames N; --preload-assets; --no-overview; --hide-cookie-banners; --keep-cookie-banners; --distance PX; --steps N; --delay MS; --columns N; --frames-per-sheet N; --frame-format png|jpeg; --frame-quality N; --direction up|down; --selector CSS; --start-top; --reload; --force-reveal-hidden; --no-sync-viewport; --no-labels; --no-frames; --frame-dir PATH", defaults: "viewport unchanged; steps=256; distance=80; delay=80 ms; frame format=jpeg", bounds: "steps<=8192; tail frames<=64; operation timeout<=21600 seconds", classification: "page-visible trusted wheel capture; output pixels/URLs may be sensitive", example: "agentfox website-scroll-snapshot /tmp/agentfox-capture" },
    CommandHelp { name: "scroll-packed-snapshot", action: "run", summary: "Capture bounded scrolling frames/contact sheets and a manifest.", usage: "agentfox website-scroll-snapshot /tmp/agentfox-capture", arguments: "OUTPUT path optional; --url URL; --output-dir DIR; --initial-wait MS; --viewport WxH; --asset-wait MS; --tail-frames N; --preload-assets; --no-overview; --hide-cookie-banners; --keep-cookie-banners; --distance PX; --steps N; --delay MS; --columns N; --frames-per-sheet N; --frame-format png|jpeg; --frame-quality N; --direction up|down; --selector CSS; --start-top; --reload; --force-reveal-hidden; --no-sync-viewport; --no-labels; --no-frames; --frame-dir PATH", defaults: "viewport unchanged; steps=256; distance=80; delay=80 ms; frame format=jpeg", bounds: "steps<=8192; tail frames<=64; operation timeout<=21600 seconds", classification: "page-visible trusted wheel capture; output pixels/URLs may be sensitive", example: "agentfox website-scroll-snapshot /tmp/agentfox-capture" },
    CommandHelp { name: "scroll-snapshot", action: "run", summary: "Capture bounded scrolling frames/contact sheets and a manifest.", usage: "agentfox website-scroll-snapshot /tmp/agentfox-capture", arguments: "OUTPUT path optional; --url URL; --output-dir DIR; --initial-wait MS; --viewport WxH; --asset-wait MS; --tail-frames N; --preload-assets; --no-overview; --hide-cookie-banners; --keep-cookie-banners; --distance PX; --steps N; --delay MS; --columns N; --frames-per-sheet N; --frame-format png|jpeg; --frame-quality N; --direction up|down; --selector CSS; --start-top; --reload; --force-reveal-hidden; --no-sync-viewport; --no-labels; --no-frames; --frame-dir PATH", defaults: "viewport unchanged; steps=256; distance=80; delay=80 ms; frame format=jpeg", bounds: "steps<=8192; tail frames<=64; operation timeout<=21600 seconds", classification: "page-visible trusted wheel capture; output pixels/URLs may be sensitive", example: "agentfox website-scroll-snapshot /tmp/agentfox-capture" },
    CommandHelp { name: "scrollshot", action: "run", summary: "Capture bounded scrolling frames/contact sheets and a manifest.", usage: "agentfox website-scroll-snapshot /tmp/agentfox-capture", arguments: "OUTPUT path optional; --url URL; --output-dir DIR; --initial-wait MS; --viewport WxH; --asset-wait MS; --tail-frames N; --preload-assets; --no-overview; --hide-cookie-banners; --keep-cookie-banners; --distance PX; --steps N; --delay MS; --columns N; --frames-per-sheet N; --frame-format png|jpeg; --frame-quality N; --direction up|down; --selector CSS; --start-top; --reload; --force-reveal-hidden; --no-sync-viewport; --no-labels; --no-frames; --frame-dir PATH", defaults: "viewport unchanged; steps=256; distance=80; delay=80 ms; frame format=jpeg", bounds: "steps<=8192; tail frames<=64; operation timeout<=21600 seconds", classification: "page-visible trusted wheel capture; output pixels/URLs may be sensitive", example: "agentfox website-scroll-snapshot /tmp/agentfox-capture" },
    CommandHelp { name: "keydown", action: "run", summary: "Dispatch a trusted key-down action.", usage: "agentfox keydown Shift", arguments: "KEY:string required", defaults: "selected page", bounds: "key/request <=1 MiB", classification: "trusted standard BiDi keyboard input", example: "agentfox keydown Shift" },
    CommandHelp { name: "keyup", action: "run", summary: "Dispatch a trusted key-up action.", usage: "agentfox keyup Shift", arguments: "KEY:string required", defaults: "selected page", bounds: "key/request <=1 MiB", classification: "trusted standard BiDi keyboard input", example: "agentfox keyup Shift" },
    CommandHelp { name: "hover", action: "run", summary: "Move the trusted pointer over a target.", usage: "agentfox hover body", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB", classification: "trusted standard BiDi pointer input", example: "agentfox hover body" },
    CommandHelp { name: "focus", action: "run", summary: "Focus a target through the native element action.", usage: "agentfox focus body", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB", classification: "explicit element-state mutation", example: "agentfox focus body" },
    CommandHelp { name: "select", action: "run", summary: "Select one or more values in a select element.", usage: "agentfox select select value", arguments: "SELECTOR:string plus at least one VALUE:string", defaults: "selected page", bounds: "request <=1 MiB", classification: "trusted standard BiDi element interaction", example: "agentfox select select value" },
    CommandHelp { name: "check", action: "run", summary: "Check a checkable target through trusted interaction.", usage: "agentfox check input", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB", classification: "trusted standard BiDi element interaction", example: "agentfox check input" },
    CommandHelp { name: "uncheck", action: "run", summary: "Uncheck a checkable target through trusted interaction.", usage: "agentfox uncheck input", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB", classification: "trusted standard BiDi element interaction", example: "agentfox uncheck input" },
    CommandHelp { name: "scroll", action: "run", summary: "Scroll with mouse notches or a touchpad pan; return actual offsets.", usage: "agentfox scroll down [PX | --notches N] [--device mouse|touchpad] [--selector SELECTOR]", arguments: "DIRECTION:up|down|left|right required; PX:non-negative integer optional; --device mouse|touchpad; --notches N (pipe mouse only); --selector SELECTOR", defaults: "device=mouse; amount=500 CSS pixels", bounds: "1..64 explicit notches; at most three mouse batches; WebSocket uses standard pixel BiDi", classification: "trusted native wheel or pan input in pipe mode", example: "agentfox scroll down --notches 2" },
    CommandHelp { name: "scrollintoview", action: "run", summary: "Scroll a target into view.", usage: "agentfox scrollintoview body", arguments: "SELECTOR:string required; --timeout INTEGER_MS", defaults: "selected page", bounds: "request <=1 MiB", classification: "element interaction; not a synthetic page event", example: "agentfox scrollintoview body" },
    CommandHelp { name: "drag", action: "run", summary: "Drag one target to another with trusted pointer input.", usage: "agentfox drag body html", arguments: "SOURCE:string and TARGET:string required", defaults: "selected page", bounds: "request <=1 MiB", classification: "trusted standard BiDi pointer input", example: "agentfox drag body html" },
    CommandHelp { name: "upload", action: "run", summary: "Assign one or more local files to a file input.", usage: "agentfox upload input /tmp/file.txt", arguments: "SELECTOR:string plus at least one FILE:path", defaults: "selected page", bounds: "request <=1 MiB; filesystem policy enforced by engine", classification: "explicit file-input mutation; paths are sensitive", example: "agentfox upload input /tmp/file.txt" },
    CommandHelp { name: "screenshot", action: "run", summary: "Capture a bounded PNG or JPEG screenshot.", usage: "agentfox screenshot /tmp/agentfox-shot.png --full", arguments: "PATH optional; --full; --selector SELECTOR; --screenshot-format png|jpeg; --screenshot-quality INTEGER", defaults: "format=png; viewport only; private temporary path when omitted", bounds: "decoded image <=16 MiB", classification: "pixel capture may contain sensitive page content", example: "agentfox screenshot /tmp/agentfox-shot.png --full" },
    CommandHelp { name: "pdf", action: "run", summary: "Print the selected context to a bounded PDF file.", usage: "agentfox pdf /tmp/agentfox.pdf", arguments: "PATH required", defaults: "native engine print settings", bounds: "decoded PDF <=64 MiB", classification: "capture may contain sensitive page content", example: "agentfox pdf /tmp/agentfox.pdf" },
    CommandHelp { name: "snapshot", action: "run", summary: "Capture the bounded accessibility-oriented snapshot and refs.", usage: "agentfox snapshot -i [--all-frames] [--deep]", arguments: "-i|--interactive; -u|--urls; -c|--compact; --all-frames; --deep; -s|--selector SELECTOR; --json", defaults: "all nodes; URLs=false; compact=false; direct frame summaries included", bounds: "serialized snapshot <=2 MiB", classification: "read-only observation; text/URLs may be sensitive", example: "agentfox snapshot -i --all-frames --deep" },
    CommandHelp { name: "eval", action: "run", summary: "Evaluate JavaScript in the selected page realm.", usage: "agentfox eval 1+1", arguments: "EXPRESSION:string, --stdin, or -b BASE64 required", defaults: "await promise; result ownership=none", bounds: "input/result bounded by native runtime", classification: "arbitrary page-realm code execution; result may be sensitive", example: "agentfox eval 1+1" },
    CommandHelp { name: "find", action: "run", summary: "Find by role or text and optionally search frames and shadow roots.", usage: "agentfox find text Example text [--all-frames] [--deep]", arguments: "KIND QUERY ACTION required; VALUE required for fill/type; --name NAME; --exact; --all-frames; --deep", defaults: "selected page", bounds: "query/request <=1 MiB", classification: "observation or trusted interaction according to ACTION", example: "agentfox find button Submit click --all-frames --deep" },
    CommandHelp { name: "wait", action: "run", summary: "Wait for time, selector, text, URL, load state, or predicate.", usage: "agentfox wait 1", arguments: "MILLISECONDS or SELECTOR; --text TEXT; --url URL; --load STATE; --fn SOURCE; --state STATE; --timeout INTEGER_MS", defaults: "milliseconds when supplied, otherwise predicate polling; timeout=30000 ms", bounds: "wait values and request are bounded", classification: "read-only synchronization; --fn executes page code", example: "agentfox wait 1" },
    CommandHelp { name: "downloads", action: "list", summary: "Compatibility alias for the managed download lifecycle.", usage: "agentfox downloads list", arguments: "alias of agentfox download ACTION", defaults: "action=list", bounds: "managed entries are bounded; files mode 0600", classification: "download lifecycle; paths are sensitive and redacted by default", example: "agentfox downloads list" },
    CommandHelp { name: "mouse", action: "run", summary: "Perform low-level trusted pointer movement/button/wheel input.", usage: "agentfox mouse move 10 20", arguments: "move X Y | down [BUTTON] | up [BUTTON] | wheel DY [DX]", defaults: "button=left; dx=0", bounds: "finite numeric coordinates/deltas required", classification: "trusted standard BiDi pointer input", example: "agentfox mouse move 10 20" },
    CommandHelp { name: "frame", action: "run", summary: "Select a frame by name, URL fragment, index, or context ID.", usage: "agentfox frame 0", arguments: "TARGET:string required", defaults: "top-level context is selected after navigation", bounds: "frame inventory and refs are context bounded", classification: "browser selection state; no hard process isolation claim", example: "agentfox frame 0" },
    CommandHelp { name: "close", action: "run", summary: "Close the selected session or all sessions.", usage: "agentfox close", arguments: "--all:boolean", defaults: "selected session", bounds: "session cleanup is bounded and awaited", classification: "destructive browser/session lifecycle mutation", example: "agentfox close" },
    CommandHelp { name: "batch", action: "run", summary: "Run quoted CLI commands sequentially.", usage: "agentfox batch \"get title\"", arguments: "one or more quoted COMMAND strings; --bail; --json (stdin array when no commands)", defaults: "continue after errors unless --bail", bounds: "inherits each command bound", classification: "compound CLI execution; actions retain their own classifications", example: "agentfox batch \"get title\"" },
    CommandHelp { name: "skill", action: "show", summary: "List, page through, or print the complete bundled AgentFox CLI skill.", usage: "agentfox skill [list|full|get SECTION]", arguments: "list | full | get core|observation|interaction|state|advanced|debugging", defaults: "action=list; Markdown output; use global --json for an object", bounds: "full guide is a bounded embedded document", classification: "read-only local documentation", example: "agentfox skill full" },
    CommandHelp { name: "skills", action: "list", summary: "List, page through, or print bundled browser workflow guidance.", usage: "agentfox skills [list|full|get SECTION]", arguments: "list | full | get SECTION", defaults: "action=list", bounds: "bounded static documentation", classification: "read-only local documentation", example: "agentfox skills list" },
    CommandHelp { name: "help", action: "show", summary: "Show canonical help for a command and optional action.", usage: "agentfox help click", arguments: "COMMAND optional; ACTION optional for action families", defaults: "top-level help when omitted", bounds: "metadata is static and bounded", classification: "read-only local metadata", example: "agentfox help click" },
    CommandHelp { name: "doctor", action: "run", summary: "Check daemon health.", usage: "agentfox doctor", arguments: "none", defaults: "configured daemon URL", bounds: "single bounded health request", classification: "read-only daemon health check", example: "agentfox doctor" },
    CommandHelp { name: "events", action: "read", summary: "Read, wait for, or continuously follow owner-scoped events.", usage: "agentfox events read --after 0", arguments: "read | wait | follow; --kind KIND; --origin ORIGIN; --after ID", defaults: "live tail; limit=16; wait_ms=10000", bounds: "32 events or 1 MiB per page; at most 30 seconds per wait", classification: "read-only sensitive browser events", example: "agentfox events read --after 0" },
    CommandHelp { name: "tab-resource", action: "status", summary: "Inspect or change a tab resource policy; discard and restore a background tab.", usage: "agentfox tab-resource status", arguments: "[ACTION] [--target TAB_ID_OR_LABEL_OR_INDEX | --resource HANDLE] [--frozen true|false]", defaults: "status of active tab", bounds: "top-level tabs only; 256 discards per session", classification: "may pause or unload a tab", example: "agentfox tab-resource status" },
    CommandHelp { name: "session", action: "show", summary: "Open, list, inspect, or close a browser session; closing retains its profile.", usage: "agentfox session list", arguments: "no action | open | list | info | close | net-check | id [--prefix TEXT] [--scope cwd|worktree|TEXT]", defaults: "no action reports selected session; account/profile flags only with open; id prefix=agentfox, scope=cwd", bounds: "session list is browser-context bounded", classification: "session metadata may include sensitive profile/resource diagnostics", example: "agentfox session list" },
];

const ACTION_HELP: &[ActionHelp] = &[
    ActionHelp { family: "debuggee-status", action: "measure", summary: "Measure actual SpiderMonkey debuggee realms without creating a Debugger.", usage: "agentfox debuggee-status", arguments: "exact parser syntax: debuggee-status", defaults: "selected session; read-only", bounds: "all reachable parent/content runtimes and registered workers; unavailable processes reported", classification: "privileged native diagnostic; diagnosticCreatesDebugger=false", example: "agentfox debuggee-status" },
    ActionHelp { family: "browsing-data", action: "clear", summary: "Clear selected origin-scoped browser data.", usage: "agentfox browsing-data clear https://example.test cookies", arguments: "exact parser syntax: browsing-data clear https://example.test cookies", defaults: "none", bounds: "type list and request<=1 MiB", classification: "destructive origin-scoped browser-data mutation", example: "agentfox browsing-data clear https://example.test cookies" },
    ActionHelp { family: "inspect", action: "graph", summary: "Inspect bounded DOM, open/closed shadow, UA, accessibility, CSS, and geometry metadata.", usage: "agentfox inspect --max-nodes 100 --depth 4", arguments: "exact parser syntax: inspect --max-nodes 100 --depth 4", defaults: "selected frame; sensitive=false", bounds: "nodes<=2000; depth bounded by engine; output<=8 MiB", classification: "read-only deep graph; text is sensitive", example: "agentfox inspect --max-nodes 100 --depth 4" },
    ActionHelp { family: "network", action: "adblock", summary: "Manage native AgentFox Shields (CLI: agentfox adblock).", usage: "agentfox adblock status|set|lists|update|rules|blocked", arguments: "set LEVEL [--scope session|account|site|context] [--site HOST]; rules add RULE... or rules clear; blocked [--cursor N] [--limit N]; --context ID for tab operations", defaults: "Shields off; selected tab; cursor=0; retained custom rules only for named accounts", bounds: "256 retained requests/tab; 128 rows/page; 512 custom rules/account, 64 KiB total", classification: "native browser request filtering; list downloads are explicit or on first enable and go daemon-direct", example: "agentfox adblock set standard --scope context" },
    ActionHelp { family: "network", action: "start", summary: "Start tab-scoped request monitoring; captures request and response bodies by default.", usage: "agentfox network start", arguments: "--no-capture-bodies; --no-streams; --max-entries N; --max-body-bytes N", defaults: "capture bodies=true; capture streams=true; retention bounded", bounds: "entries<=2048; each body<=1 MiB; collector<=32 MiB", classification: "starts bounded sensitive network capture; values remain redacted unless requested", example: "agentfox network start" },
    ActionHelp { family: "network", action: "status", summary: "Report whether network monitoring and body capture are active.", usage: "agentfox network status", arguments: "--context CONTEXT", defaults: "selected tab", bounds: "bounded status object", classification: "read-only monitoring state", example: "agentfox network status" },
    ActionHelp { family: "network", action: "list", summary: "List retained requests; request body values require both body and sensitive output flags.", usage: "agentfox network list --include-bodies --include-sensitive", arguments: "--include-bodies; --include-sensitive; --filter-url TEXT; --filter-method METHOD; --filter-status CODE; --limit N; --offset N", defaults: "body content omitted; sensitive values redacted", bounds: "limit<=512 without bodies or 20 with bodies; result<=8 MiB", classification: "read-only retained network data", example: "agentfox network list --include-bodies --include-sensitive" },
    ActionHelp { family: "network", action: "get", summary: "Get one retained request; includes bounded bodies by default.", usage: "agentfox network get REQUEST_ID --include-sensitive", arguments: "REQUEST_ID required; --no-bodies; --include-sensitive", defaults: "include bodies=true; sensitive values redacted", bounds: "each body<=1 MiB; result<=8 MiB", classification: "read-only retained request and body data", example: "agentfox network get request-id --include-sensitive" },
    ActionHelp { family: "network", action: "stop", summary: "Stop monitoring after retaining bounded captured bodies.", usage: "agentfox network stop", arguments: "--no-retain-bodies", defaults: "retain bodies=true", bounds: "up to 256 request body pairs retained; collector<=32 MiB", classification: "monitor lifecycle mutation", example: "agentfox network stop" },
    ActionHelp { family: "cookies", action: "list", summary: "List cookies, optionally filtering a domain and its subdomains.", usage: "agentfox cookies list --domain example.com --include-sensitive", arguments: "--domain DOMAIN; --name NAME; --path PATH; --max-cookies N; --include-sensitive", defaults: "all domains; values redacted", bounds: "cookies<=4096; result<=8 MiB", classification: "read-only sensitive browser state", example: "agentfox cookies list --domain example.com --include-sensitive" },
    ActionHelp { family: "cookies", action: "export", summary: "Export filtered cookies as JSON or a curl-compatible Netscape cookie jar.", usage: "agentfox cookies export /tmp/cookies.txt --domain example.com --format netscape --include-sensitive", arguments: "PATH required; --domain DOMAIN; --cookie-path PATH; --format json|netscape; --max-cookies N; --include-sensitive", defaults: "format=json; all domains; values redacted", bounds: "cookies<=4096; output<=8 MiB; file mode=0600", classification: "explicit sensitive browser-state export", example: "agentfox cookies export /tmp/cookies.txt --domain example.com --format netscape --include-sensitive" },
];

const GLOBAL_OPTIONS: &[(&str, &str, &str)] = &[
    (
        "--proxy-password-stdin",
        "off",
        "read proxy password from piped input rather than argv",
    ),
    (
        "--use-account-network",
        "off",
        "require the named account's saved proxy or VPN",
    ),
    (
        "--session NAME",
        "AGENTFOX_SESSION or default",
        "live browser identity; use for parallel tasks",
    ),
    (
        "--account NAME",
        "ephemeral",
        "persistent login and browser state under a named account",
    ),
    ("--json", "false", "machine-readable output"),
    (
        "--debug",
        "false",
        "CLI diagnostics; does not enable forensic debugger access",
    ),
    (
        "--headed|--virtual|--headless",
        "configured render mode",
        "browser rendering mode",
    ),
    (
        "--web-push",
        "false",
        "enable AgentFox Web Push connections for the new browser session",
    ),
    (
        "--engine-transport pipe|websocket",
        "pipe",
        "zero-listener pipe or loopback WebDriver BiDi WebSocket",
    ),
    (
        "--bidi-port PORT",
        "0",
        "WebSocket mode port; zero selects an ephemeral loopback port",
    ),
    ("--proxy URL", "none", "browser proxy"),
    (
        "--profile DIR",
        "none",
        "advanced explicit persistent profile path",
    ),
    (
        "--restore [NAME]",
        "current session",
        "legacy alias for --account",
    ),
    ("--launch-options JSON", "{}", "advanced launch object"),
    ("--context-options JSON", "{}", "advanced context object"),
    ("--host HOST", "127.0.0.1", "daemon bind host"),
    ("--port PORT", "configured/18764", "daemon TCP port"),
    (
        "--api-token TOKEN",
        "AGENTFOX_TOKEN/config",
        "bearer token; never logged",
    ),
];

pub(super) fn native_command_spec(name: &str) -> Option<&'static NativeCommandSpec> {
    NATIVE_COMMAND_SPECS.iter().find(|spec| spec.name == name)
}
pub fn is_native_command(name: &str) -> bool {
    native_command_spec(name).is_some()
}
pub(super) fn default_json(value: DefaultValue) -> Option<Value> {
    match value {
        DefaultValue::None => None,
        DefaultValue::String(value) => Some(json!(value)),
        DefaultValue::Boolean(value) => Some(json!(value)),
        DefaultValue::Integer(value) => Some(json!(value)),
        DefaultValue::Number(value) => Some(json!(value)),
        DefaultValue::Object => Some(json!({})),
        DefaultValue::ArrayString(values) => Some(json!(values)),
    }
}
fn required_when_json(condition: RequiredWhen) -> Value {
    match condition {
        RequiredWhen::Never => json!({"kind":"never"}),
        RequiredWhen::Always => json!({"kind":"always"}),
        RequiredWhen::Equals(field, value) => json!({"kind":"equals","field":field,"value":value}),
        RequiredWhen::In(field, values) => json!({"kind":"in","field":field,"values":values}),
    }
}

#[derive(Clone)]
struct EffectiveField {
    top: Vec<String>,
    options: Vec<String>,
    fallback: DefaultValue,
}

impl EffectiveField {
    fn is_present(&self, top: &Map<String, Value>, options: Option<&Map<String, Value>>) -> bool {
        self.fallback != DefaultValue::None
            || self.top.iter().any(|name| top.contains_key(name))
            || options
                .is_some_and(|options| self.options.iter().any(|name| options.contains_key(name)))
    }

    fn present_schema(&self) -> Value {
        if self.fallback != DefaultValue::None {
            return json!({});
        }
        let mut alternatives = self
            .top
            .iter()
            .map(|name| json!({"required":[name]}))
            .collect::<Vec<_>>();
        if !self.options.is_empty() {
            alternatives.push(json!({"required":["options"],"properties":{"options":{"anyOf":self.options.iter().map(|name|json!({"required":[name]})).collect::<Vec<_>>()}}}));
        }
        json!({"anyOf":alternatives})
    }

    fn match_schema(&self, property: Value) -> Value {
        let top_absent = if self.top.is_empty() {
            json!({})
        } else {
            json!({"not":{"anyOf":self.top.iter().map(|name|json!({"required":[name]})).collect::<Vec<_>>()}})
        };
        let mut alternatives = self
            .top
            .iter()
            .map(|name| json!({"required":[name],"properties":{name:property.clone()}}))
            .collect::<Vec<_>>();
        if !self.options.is_empty() {
            alternatives.push(json!({"allOf":[top_absent.clone(),{"required":["options"],"properties":{"options":{"anyOf":self.options.iter().map(|name|json!({"required":[name],"properties":{name:property.clone()}})).collect::<Vec<_>>()}}}]}));
        }
        let options_absent = if self.options.is_empty() {
            json!({})
        } else {
            json!({"anyOf":[{"not":{"required":["options"]}},{"properties":{"options":{"not":{"anyOf":self.options.iter().map(|name|json!({"required":[name]})).collect::<Vec<_>>()}}}}]})
        };
        alternatives.push(json!({"allOf":[top_absent,options_absent]}));
        json!({"anyOf":alternatives})
    }

    fn string<'a>(
        &self,
        top: &'a Map<String, Value>,
        options: Option<&'a Map<String, Value>>,
    ) -> Option<&'a str> {
        self.top
            .iter()
            .find_map(|name| top.get(name).and_then(Value::as_str))
            .or_else(|| {
                options.and_then(|options| {
                    self.options
                        .iter()
                        .find_map(|name| options.get(name).and_then(Value::as_str))
                })
            })
            .or(match self.fallback {
                DefaultValue::String(value) => Some(value),
                _ => None,
            })
    }

    fn schema(&self, values: &[&str]) -> Value {
        let present =
            |name: &String| json!({"required":[name],"properties":{name:{"enum":values}}});
        let top_absent = if self.top.is_empty() {
            json!({})
        } else {
            json!({"not":{"anyOf":self.top.iter().map(|name|json!({"required":[name]})).collect::<Vec<_>>()}})
        };
        let mut alternatives = self.top.iter().map(present).collect::<Vec<_>>();
        if !self.options.is_empty() {
            alternatives.push(json!({"allOf":[
                top_absent.clone(),
                {"required":["options"],"properties":{"options":{"anyOf":self.options.iter().map(present).collect::<Vec<_>>()}}}
            ]}));
        }
        if matches!(self.fallback, DefaultValue::String(value) if values.contains(&value)) {
            let options_absent = if self.options.is_empty() {
                json!({})
            } else {
                json!({"anyOf":[
                    {"not":{"required":["options"]}},
                    {"properties":{"options":{"not":{"anyOf":self.options.iter().map(|name|json!({"required":[name]})).collect::<Vec<_>>()}}}}
                ]})
            };
            alternatives.push(json!({"allOf":[top_absent,options_absent]}));
        }
        json!({"anyOf":alternatives})
    }
}

fn native_effective_field(fields: &[FieldSpec], name: &str) -> EffectiveField {
    EffectiveField {
        top: vec![name.to_string()],
        options: vec![],
        fallback: fields
            .iter()
            .find(|field| field.name == name)
            .map_or(DefaultValue::None, |field| field.default),
    }
}

pub(super) fn condition_matches(
    fields: &[FieldSpec],
    condition: RequiredWhen,
    object: &Map<String, Value>,
) -> bool {
    match condition {
        RequiredWhen::Never => false,
        RequiredWhen::Always => true,
        RequiredWhen::Equals(field, value) => {
            native_effective_field(fields, field).string(object, None) == Some(value)
        }
        RequiredWhen::In(field, values) => native_effective_field(fields, field)
            .string(object, None)
            .is_some_and(|value| values.contains(&value)),
    }
}

fn required_when_condition_schema(
    fields: &[FieldSpec],
    condition: RequiredWhen,
    map_name: impl Fn(&str) -> String,
) -> Option<Value> {
    let (field, values) = match condition {
        RequiredWhen::Never | RequiredWhen::Always => return None,
        RequiredWhen::Equals(field, value) => (field, vec![value]),
        RequiredWhen::In(field, values) => (field, values.to_vec()),
    };
    let name = map_name(field);
    Some(
        EffectiveField {
            top: vec![name],
            options: vec![],
            fallback: native_effective_field(fields, field).fallback,
        }
        .schema(&values),
    )
}

fn conditional_required_schemas(
    fields: &[FieldSpec],
    map_name: impl Copy + Fn(&str) -> String,
) -> Vec<Value> {
    fields
        .iter()
        .filter(|field| field.default == DefaultValue::None)
        .filter_map(|field| {
            let condition = required_when_condition_schema(fields, field.required_when, map_name)?;
            Some(json!({"if":condition,"then":{"required":[map_name(field.name)]}}))
        })
        .collect()
}

pub(super) fn scalar_parts(
    node: &SchemaNode,
) -> Option<(ScalarType, &'static [&'static str], Bounds)> {
    match node {
        SchemaNode::Scalar {
            kind,
            enum_values,
            bounds,
        } => Some((*kind, enum_values, *bounds)),
        _ => None,
    }
}

fn scalar_type_name(kind: ScalarType) -> Option<&'static str> {
    match kind {
        ScalarType::Any => None,
        ScalarType::String => Some("string"),
        ScalarType::Boolean => Some("boolean"),
        ScalarType::Integer => Some("integer"),
        ScalarType::Number => Some("number"),
    }
}

fn canonical_bounds(kind: ScalarType, mut bounds: Bounds) -> Bounds {
    if kind == ScalarType::Integer {
        bounds.minimum.get_or_insert(MIN_SAFE_INTEGER);
        bounds.maximum.get_or_insert(MAX_SAFE_INTEGER);
    }
    bounds
}

fn bounds_schema(schema: &mut Map<String, Value>, bounds: Bounds) {
    if let Some(value) = bounds.minimum {
        schema.insert("minimum".into(), json!(value));
    }
    if let Some(value) = bounds.maximum {
        schema.insert("maximum".into(), json!(value));
    }
    if let Some(value) = bounds.min_length {
        schema.insert("minLength".into(), json!(value));
    }
    if let Some(value) = bounds.max_length {
        schema.insert("maxLength".into(), json!(value));
    }
}

fn node_schema(node: &SchemaNode) -> Value {
    match node {
        SchemaNode::AccountName => {
            json!({"type":"string","minLength":1,"maxLength":128,"pattern":ACCOUNT_NAME_PATTERN})
        }
        SchemaNode::LaunchOptions => {
            let mut schema = node_schema(&LAUNCH_OBJECT_NODE);
            schema["not"] = json!({"anyOf":[{"required":["account","user_data_dir"]},{"required":["proxy","vpn"]}]});
            schema
        }
        SchemaNode::Scalar {
            kind,
            enum_values,
            bounds,
        } => {
            let mut schema = Map::new();
            if let Some(kind) = scalar_type_name(*kind) {
                schema.insert("type".into(), json!(kind));
            }
            if !enum_values.is_empty() {
                schema.insert("enum".into(), json!(enum_values));
            }
            bounds_schema(&mut schema, canonical_bounds(*kind, *bounds));
            Value::Object(schema)
        }
        SchemaNode::Array {
            items,
            min_items,
            max_items,
        } => {
            let mut schema = Map::from_iter([
                ("type".into(), json!("array")),
                ("items".into(), node_schema(items)),
            ]);
            if let Some(value) = min_items {
                schema.insert("minItems".into(), json!(value));
            }
            if let Some(value) = max_items {
                schema.insert("maxItems".into(), json!(value));
            }
            Value::Object(schema)
        }
        SchemaNode::Object(object) => {
            let properties = object
                .properties
                .iter()
                .map(|field| (field.name.into(), field_schema(field)))
                .collect::<Map<_, _>>();
            let mut schema = Map::from_iter([
                ("type".into(), json!("object")),
                ("properties".into(), Value::Object(properties)),
                (
                    "additionalProperties".into(),
                    match object.additional {
                        AdditionalProperties::Deny => Value::Bool(false),
                        AdditionalProperties::Typed(node) => node_schema(node),
                        AdditionalProperties::Arbitrary => Value::Bool(true),
                    },
                ),
            ]);
            let required = object
                .properties
                .iter()
                .filter(|field| field.required_when == RequiredWhen::Always)
                .map(|field| json!(field.name))
                .collect::<Vec<_>>();
            if !required.is_empty() {
                schema.insert("required".into(), Value::Array(required));
            }
            let conditions = conditional_required_schemas(object.properties, str::to_string);
            if !conditions.is_empty() {
                schema.insert("allOf".into(), Value::Array(conditions));
            }
            if let Some(value) = object.min_properties {
                schema.insert("minProperties".into(), json!(value));
            }
            if let Some(value) = object.max_properties {
                schema.insert("maxProperties".into(), json!(value));
            }
            Value::Object(schema)
        }
        SchemaNode::OneOf(nodes) => {
            json!({"oneOf": nodes.iter().map(node_schema).collect::<Vec<_>>() })
        }
    }
}

fn field_schema(field: &FieldSpec) -> Value {
    let mut schema = node_schema(&field.schema)
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let Some(default) = default_json(field.default) {
        schema.insert("default".into(), default);
    }
    schema.insert("description".into(), json!(field.description));
    Value::Object(schema)
}

fn field_manifest_schema(field: &FieldSpec) -> Value {
    let mut schema = field_schema(field)
        .as_object()
        .cloned()
        .expect("field schema is an object");
    schema.insert(
        "x-agentfox-unconditionallyRequired".into(),
        json!(field.required_when == RequiredWhen::Always),
    );
    schema.insert(
        "x-agentfox-requiredWhen".into(),
        required_when_json(field.required_when),
    );
    schema.insert(
        "x-agentfox-hasDefault".into(),
        json!(field.default != DefaultValue::None),
    );
    schema.insert(
        "x-agentfox-defaultState".into(),
        json!(if field.default == DefaultValue::None {
            "none"
        } else {
            "value"
        }),
    );
    schema.insert("x-agentfox-classification".into(), json!(field.caveat));
    schema.insert("x-agentfox-caveat".into(), json!(field.caveat));
    schema.insert("x-agentfox-provenance".into(), json!(field.provenance));
    Value::Object(schema)
}
fn field_cardinality_schema(
    cardinality: FieldCardinality,
    map_name: impl Copy + Fn(&str) -> String,
) -> Option<Value> {
    let fields = cardinality.fields();
    if fields.is_empty() {
        return None;
    }
    let at_least_one = || json!({"anyOf": fields.iter().map(|name| json!({"required":[map_name(name)]})).collect::<Vec<_>>()});
    let at_most_one = || {
        json!({"not":{"anyOf": fields.iter().enumerate().flat_map(|(index, left)| {
            fields[index + 1..]
                .iter()
                .map(move |right| json!({"required":[map_name(left),map_name(right)]}))
        }).collect::<Vec<_>>()}})
    };
    Some(match cardinality {
        FieldCardinality::None => return None,
        FieldCardinality::AtLeastOne(_) => at_least_one(),
        FieldCardinality::ExactlyOne(_) => json!({"allOf":[at_least_one(),at_most_one()]}),
        FieldCardinality::AtMostOne(_) => at_most_one(),
    })
}

fn rule_effect_schema(rule: &PayloadRule, map_name: impl Copy + Fn(&str) -> String) -> Value {
    let mut effects = Vec::new();
    if !rule.field_schemas.is_empty() {
        effects.push(json!({"properties":rule.field_schemas.iter().map(|constraint|(map_name(constraint.field),node_schema(constraint.schema))).collect::<Map<_,_>>() }));
    }
    if !rule.require.is_empty() {
        effects.push(
            json!({"required":rule.require.iter().map(|name|map_name(name)).collect::<Vec<_>>()}),
        );
    }
    if let Some(cardinality) = field_cardinality_schema(rule.cardinality, map_name) {
        effects.push(cardinality);
    }
    if !rule.forbid.is_empty() {
        effects.push(json!({"not":{"anyOf":rule.forbid.iter().map(|name|json!({"required":[map_name(name)]})).collect::<Vec<_>>()}}));
    }
    match effects.len() {
        0 => json!({}),
        1 => effects.pop().unwrap(),
        _ => json!({"allOf":effects}),
    }
}

fn rule_condition_schema(
    spec: &NativeCommandSpec,
    rule: &PayloadRule,
    map_name: impl Copy + Fn(&str) -> String,
) -> Value {
    let mut schema = rule_effect_schema(rule, map_name);
    if !rule.when.is_empty() {
        let conditions = rule
            .when
            .iter()
            .filter_map(|condition| {
                required_when_condition_schema(
                    spec.fields,
                    RequiredWhen::Equals(condition.field, condition.value),
                    map_name,
                )
            })
            .collect::<Vec<_>>();
        schema = json!({"if":{"allOf":conditions},"then":schema});
    }
    debug_assert!(rule.when.iter().all(|condition| spec
        .fields
        .iter()
        .any(|field| field.name == condition.field)));
    debug_assert!(rule
        .require
        .iter()
        .copied()
        .chain(rule.cardinality.fields().iter().copied())
        .chain(rule.field_schemas.iter().map(|constraint| constraint.field))
        .chain(rule.defaults.iter().map(|default| default.field))
        .chain(rule.forbid.iter().copied())
        .all(|name| spec.fields.iter().any(|field| field.name == name)));
    schema
}

fn contract_discriminator(spec: &NativeCommandSpec) -> &'static str {
    if matches!(spec.name, "get" | "set") {
        "kind"
    } else {
        "action"
    }
}

fn storage_action_schema(map_name: impl Copy + Fn(&str) -> String) -> Value {
    let area = map_name("area");
    let action = map_name("action");
    json!({"oneOf":STORAGE_ACTIONS.iter().map(|(value,actions)|json!({
        "required":[&area],
        "properties":{area.clone():{"const":value},action.clone():{"enum":actions}},
    })).collect::<Vec<_>>()})
}

fn schema_for(spec: &NativeCommandSpec, manifest_metadata: bool) -> Value {
    let properties = spec
        .fields
        .iter()
        .map(|field| {
            (
                field.name.to_string(),
                if manifest_metadata {
                    field_manifest_schema(field)
                } else {
                    field_schema(field)
                },
            )
        })
        .collect::<Map<_, _>>();
    let required = spec
        .fields
        .iter()
        .filter(|field| field.required_when == RequiredWhen::Always)
        .map(|field| field.name)
        .collect::<Vec<_>>();
    let mut constraints = conditional_required_schemas(spec.fields, str::to_string);
    let discriminator = contract_discriminator(spec);
    constraints.extend(spec.contracts.iter().map(|contract| {
        json!({
            "if":required_when_condition_schema(spec.fields,RequiredWhen::Equals(discriminator,contract.action),str::to_string).expect("contract condition"),
            "then":{"required":contract.required},
        })
    }));
    constraints.extend(
        spec.rules
            .iter()
            .map(|rule| rule_condition_schema(spec, rule, str::to_string)),
    );
    if spec.name == "storage" {
        constraints.push(storage_action_schema(str::to_string));
    }
    let mut schema = json!({"type":"object","additionalProperties":false,"properties":properties});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    if !constraints.is_empty() {
        schema["allOf"] = Value::Array(constraints);
    }
    schema
}

fn object_schema(spec: &NativeCommandSpec) -> Value {
    schema_for(spec, false)
}

fn manifest_object_schema(spec: &NativeCommandSpec) -> Value {
    schema_for(spec, true)
}

pub(super) fn rule_matches(
    spec: &NativeCommandSpec,
    rule: &PayloadRule,
    object: &Map<String, Value>,
) -> bool {
    rule.when.iter().all(|condition| {
        let field = native_effective_field(spec.fields, condition.field);
        field.is_present(object, None) && field.string(object, None) == Some(condition.value)
    })
}

fn required_for<'a>(
    spec: &'a NativeCommandSpec,
    object: &'a Map<String, Value>,
) -> impl Iterator<Item = &'a str> {
    let discriminator = contract_discriminator(spec);
    let action = native_effective_field(spec.fields, discriminator).string(object, None);
    spec.fields
        .iter()
        .filter(move |field| {
            condition_matches(spec.fields, field.required_when, object)
                && field.default == DefaultValue::None
        })
        .map(|field| field.name)
        .chain(
            spec.contracts
                .iter()
                .filter(move |contract| Some(contract.action) == action)
                .flat_map(|contract| contract.required.iter().copied()),
        )
        .chain(
            spec.rules
                .iter()
                .filter(move |rule| rule_matches(spec, rule, object))
                .flat_map(|rule| rule.require.iter().copied()),
        )
}
fn node_matches(value: &Value, node: &SchemaNode) -> bool {
    match node {
        SchemaNode::AccountName => value
            .as_str()
            .is_some_and(|name| validate_account_name(name).is_ok()),
        SchemaNode::LaunchOptions => {
            node_matches(value, &LAUNCH_OBJECT_NODE)
                && !(value.get("account").is_some() && value.get("user_data_dir").is_some())
                && !(value.get("proxy").is_some() && value.get("vpn").is_some())
        }
        SchemaNode::Scalar {
            kind,
            enum_values,
            bounds,
        } => {
            let type_ok = match kind {
                ScalarType::Any => true,
                ScalarType::String => value.is_string(),
                ScalarType::Boolean => value.is_boolean(),
                ScalarType::Integer => {
                    value.as_i64().is_some()
                        || value.as_u64().is_some()
                        || value
                            .as_f64()
                            .is_some_and(|number| number.is_finite() && number.fract() == 0.0)
                }
                ScalarType::Number => value.is_number(),
            };
            if !type_ok {
                return false;
            }
            if !enum_values.is_empty()
                && !value
                    .as_str()
                    .is_some_and(|value| enum_values.contains(&value))
            {
                return false;
            }
            if let Some(value) = value.as_f64() {
                let bounds = canonical_bounds(*kind, *bounds);
                if !value.is_finite()
                    || bounds.minimum.is_some_and(|minimum| value < minimum)
                    || bounds.maximum.is_some_and(|maximum| value > maximum)
                {
                    return false;
                }
            }
            if let Some(value) = value.as_str() {
                if bounds
                    .min_length
                    .is_some_and(|minimum| value.chars().count() < minimum)
                    || bounds
                        .max_length
                        .is_some_and(|maximum| value.chars().count() > maximum)
                {
                    return false;
                }
            }
            true
        }
        SchemaNode::Array {
            items,
            min_items,
            max_items,
        } => value.as_array().is_some_and(|values| {
            !min_items.is_some_and(|minimum| values.len() < minimum)
                && !max_items.is_some_and(|maximum| values.len() > maximum)
                && values.iter().all(|value| node_matches(value, items))
        }),
        SchemaNode::Object(spec) => value.as_object().is_some_and(|object| {
            !spec
                .min_properties
                .is_some_and(|minimum| object.len() < minimum)
                && !spec
                    .max_properties
                    .is_some_and(|maximum| object.len() > maximum)
                && spec
                    .properties
                    .iter()
                    .filter(|field| condition_matches(spec.properties, field.required_when, object))
                    .all(|field| object.contains_key(field.name))
                && object.iter().all(|(name, value)| {
                    spec.properties
                        .iter()
                        .find(|field| field.name == name)
                        .map_or_else(
                            || match spec.additional {
                                AdditionalProperties::Deny => false,
                                AdditionalProperties::Typed(node) => {
                                    !name.is_empty() && node_matches(value, node)
                                }
                                AdditionalProperties::Arbitrary => true,
                            },
                            |field| node_matches(value, &field.schema),
                        )
                })
        }),
        SchemaNode::OneOf(nodes) => nodes.iter().any(|node| node_matches(value, node)),
    }
}

fn value_matches(value: &Value, field: &FieldSpec) -> bool {
    node_matches(value, &field.schema)
}
pub fn validate_native_payload(command: &str, payload: &Value) -> Result<(), String> {
    validate_native_command(command, payload).map(|_| ())
}

pub(super) fn validate_native_payload_spec(
    spec: &NativeCommandSpec,
    payload: &Value,
) -> Result<(), String> {
    let command = spec.name;
    let object = payload
        .as_object()
        .ok_or_else(|| "native command payload must be a JSON object".to_string())?;
    if let Some(name) = object
        .keys()
        .find(|name| !spec.fields.iter().any(|field| field.name == name.as_str()))
    {
        return Err(format!(
            "Unknown payload field {name:?} for command {command:?}"
        ));
    }
    if let Some(name) = required_for(spec, object).find(|name| !object.contains_key(*name)) {
        return Err(format!("{name} is required for command {command:?}"));
    }
    for rule in spec
        .rules
        .iter()
        .filter(|rule| rule_matches(spec, rule, object))
    {
        let fields = rule.cardinality.fields();
        let count = fields
            .iter()
            .filter(|name| object.contains_key(**name))
            .count();
        let valid = match rule.cardinality {
            FieldCardinality::None => true,
            FieldCardinality::AtLeastOne(_) => count >= 1,
            FieldCardinality::ExactlyOne(_) => count == 1,
            FieldCardinality::AtMostOne(_) => count <= 1,
        };
        if !valid {
            let requirement = match rule.cardinality {
                FieldCardinality::None => unreachable!(),
                FieldCardinality::AtLeastOne(_) => "at least one",
                FieldCardinality::ExactlyOne(_) => "exactly one",
                FieldCardinality::AtMostOne(_) => "at most one",
            };
            return Err(format!(
                "{requirement} of {} is required for command {command:?}",
                fields.join(", ")
            ));
        }
        if let Some(constraint) = rule.field_schemas.iter().find(|constraint| {
            object
                .get(constraint.field)
                .is_some_and(|value| !node_matches(value, constraint.schema))
        }) {
            return Err(format!(
                "Payload field {:?} does not match its action-specific canonical schema",
                constraint.field
            ));
        }
        if let Some(name) = rule.forbid.iter().find(|name| object.contains_key(**name)) {
            return Err(format!(
                "{name} is not valid for command {command:?} in this mode"
            ));
        }
    }
    for (name, value) in object {
        let field = spec
            .fields
            .iter()
            .find(|field| field.name == name)
            .expect("known field");
        if !value_matches(value, field) {
            return Err(format!(
                "Payload field {name:?} does not match its canonical schema: {:?}",
                field.schema
            ));
        }
    }
    if command == "storage" {
        let area = object
            .get("area")
            .and_then(Value::as_str)
            .expect("validated storage area");
        let action = native_effective_field(spec.fields, "action")
            .string(object, None)
            .expect("storage action default");
        let valid = STORAGE_ACTIONS
            .iter()
            .any(|(candidate, actions)| *candidate == area && actions.contains(&action));
        if !valid {
            return Err(format!(
                "storage action {action:?} is not valid for area {area:?}"
            ));
        }
    }
    if command == "storage"
        && matches!(
            object.get("area").and_then(Value::as_str),
            Some("local") | Some("session")
        )
    {
        for name in ["key", "value"] {
            if object.get(name).is_some_and(|value| !value.is_string()) {
                return Err(format!("Web Storage {name} must be a string"));
            }
        }
    }
    Ok(())
}
fn native_command_json(spec: &NativeCommandSpec) -> Value {
    json!({"name":spec.name,"payloadSchema":manifest_object_schema(spec),"defaults":spec.defaults,"bounds":spec.bounds,"classification":spec.classification,"example":serde_json::from_str::<Value>(spec.example).expect("valid example"),"cliExample":format!("agentfox command {} '{}'",spec.name,spec.example),"http":{"routes":HTTP_COMMAND_ROUTES,"sessionField":"session","commandField":"command","payloadField":"payload"},"mcp":{"tool":"browser.command","sessionField":"session","commandField":"command","payloadField":"payload"},"supported":true})
}

fn session_schema() -> Value {
    json!({
        "type":"string",
        "default":"default",
        "minLength":1,
        "maxLength":128,
        "pattern":"^[A-Za-z0-9._-]+$",
        "not":{"enum":[".",".."]}
    })
}

pub(crate) fn validate_session_id(session: &str) -> Result<(), String> {
    if session.is_empty()
        || session.len() > 128
        || matches!(session, "." | "..")
        || !session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err("session must contain 1..128 ASCII letters, digits, '.', '-', or '_'".into());
    }
    Ok(())
}

fn validate_mcp_session(value: Option<&Value>) -> Result<String, String> {
    let session = match value {
        None => "default",
        Some(Value::String(session)) => session,
        Some(_) => return Err("session must be a string".into()),
    };
    validate_session_id(session)?;
    Ok(session.into())
}

fn tool_discriminator(tool: McpTool) -> &'static str {
    match tool {
        McpTool::Act => "action",
        McpTool::See => "view",
        McpTool::State => "op",
    }
}

fn binding_names(binding: &McpBinding, native: &str, _include_native: bool) -> Vec<String> {
    let mut names = binding
        .aliases
        .iter()
        .filter(|alias| alias.native == native)
        .map(|alias| alias.external.to_string())
        .collect::<Vec<_>>();
    if !names.iter().any(|name| name == native) {
        names.push(native.to_string());
    }
    names
}

fn binding_effective_field(
    binding: &McpBinding,
    spec: &NativeCommandSpec,
    native: &str,
    include_options: bool,
) -> EffectiveField {
    let tool_field = tool_discriminator(binding.tool);
    let top = if native == tool_field {
        Vec::new()
    } else {
        binding_names(binding, native, true)
    };
    let options = if include_options {
        binding_names(binding, native, false)
    } else {
        Vec::new()
    };
    let fallback = binding
        .defaults
        .iter()
        .find(|(name, _)| *name == native)
        .map(|(_, value)| *value)
        .or_else(|| {
            spec.fields
                .iter()
                .find(|field| field.name == native)
                .map(|field| field.default)
        })
        .unwrap_or(DefaultValue::None);
    EffectiveField {
        top,
        options,
        fallback,
    }
}

fn binding_schema(binding: &McpBinding, include_options: bool) -> Value {
    let tool_field = tool_discriminator(binding.tool);
    let Some(command) = binding.command else {
        let mut properties = Map::from_iter([
            (
                tool_field.into(),
                json!({"type":"string","const":binding.discriminator}),
            ),
            ("session".into(), session_schema()),
        ]);
        if binding.terminal == Some(McpTerminal::Skill) {
            properties.insert(
                "action".into(),
                json!({"type":"string","enum":["list","get","full"]}),
            );
            properties.insert(
                "section".into(),
                json!({"type":"string","enum":crate::skill::SKILL_SECTIONS}),
            );
        } else if binding.terminal == Some(McpTerminal::Capabilities) {
            properties.insert(
                "topic".into(),
                json!({"type":"string","minLength":1,"maxLength":128,"description":"Optional command or action topic; omit for the full canonical manifest."}),
            );
        }
        return json!({"type":"object","additionalProperties":false,"properties":properties,"required":[tool_field]});
    };
    let spec = native_command_spec(command).expect("MCP binding command");
    let effective = |native: &str| binding_effective_field(binding, spec, native, include_options);
    let top_names = |native: &str| effective(native).top;
    let option_names = |native: &str| effective(native).options;
    let top_properties = spec
        .fields
        .iter()
        .flat_map(|field| {
            top_names(field.name)
                .into_iter()
                .map(move |name| (name, field_schema(field)))
        })
        .collect::<Map<_, _>>();
    let option_properties = spec
        .fields
        .iter()
        .flat_map(|field| {
            option_names(field.name)
                .into_iter()
                .map(move |name| (name, field_schema(field)))
        })
        .collect::<Map<_, _>>();
    let mut properties = top_properties;
    properties.insert(
        tool_field.into(),
        json!({"type":"string","const":binding.discriminator}),
    );
    properties.insert("session".into(), session_schema());
    if include_options {
        properties.insert(
            "options".into(),
            json!({
                "type":"object","additionalProperties":false,"properties":option_properties,
                "description":"Native payload fields; explicit top-level values win over options."
            }),
        );
    }
    let effective_present = |name: &str| effective(name).present_schema();
    let effective_equals = |name: &str, value: Value| {
        let values = value.as_str().map_or_else(Vec::new, |value| vec![value]);
        effective(name).schema(&values)
    };
    let effective_matches = |name: &str, property: Value| effective(name).match_schema(property);
    let mut constraints = Vec::new();
    // Every supplied spelling is independently typed, including overridden options.
    for field in spec.fields {
        let property = node_schema(&field.schema);
        for name in top_names(field.name) {
            constraints.push(
                json!({"if":{"required":[&name]},"then":{"properties":{name:property.clone()}}}),
            );
        }
        for name in option_names(field.name) {
            constraints.push(json!({"if":{"required":["options"],"properties":{"options":{"required":[&name]}}},"then":{"properties":{"options":{"properties":{name:property.clone()}}}}}));
        }
        let top_aliases = top_names(field.name);
        if top_aliases.len() > 1 {
            constraints.push(json!({"not":{"anyOf":top_aliases.iter().enumerate().flat_map(|(index,left)|top_aliases[index+1..].iter().map(move |right|json!({"required":[left,right]}))).collect::<Vec<_>>()}}));
        }
        let option_aliases = option_names(field.name);
        if option_aliases.len() > 1 {
            constraints.push(json!({"properties":{"options":{"not":{"anyOf":option_aliases.iter().enumerate().flat_map(|(index,left)|option_aliases[index+1..].iter().map(move |right|json!({"required":[left,right]}))).collect::<Vec<_>>()}}}}));
        }
    }
    for field in spec.fields {
        match field.required_when {
            RequiredWhen::Never => {}
            RequiredWhen::Always if field.default == DefaultValue::None => {
                constraints.push(effective_present(field.name));
            }
            RequiredWhen::Equals(condition, value) if field.default == DefaultValue::None => {
                constraints.push(json!({"if":effective_equals(condition,json!(value)),"then":effective_present(field.name)}));
            }
            RequiredWhen::In(condition, values) if field.default == DefaultValue::None => {
                constraints.push(json!({"if":{"anyOf":values.iter().map(|value|effective_equals(condition,json!(value))).collect::<Vec<_>>()},"then":effective_present(field.name)}));
            }
            _ => {}
        }
    }
    let native_discriminator = contract_discriminator(spec);
    for contract in spec.contracts {
        constraints.push(json!({
            "if":effective_equals(native_discriminator,json!(contract.action)),
            "then":{"allOf":contract.required.iter().map(|name|effective_present(name)).collect::<Vec<_>>()}
        }));
    }
    for rule in spec.rules {
        let conditions = rule
            .when
            .iter()
            .map(|condition| effective_equals(condition.field, json!(condition.value)))
            .collect::<Vec<_>>();
        let condition = match conditions.len() {
            0 => json!({}),
            1 => conditions.into_iter().next().unwrap(),
            _ => json!({"allOf":conditions}),
        };
        let mut effects = rule
            .require
            .iter()
            .map(|name| effective_present(name))
            .collect::<Vec<_>>();
        if matches!(
            rule.cardinality,
            FieldCardinality::AtLeastOne(_) | FieldCardinality::ExactlyOne(_)
        ) {
            effects.push(json!({"anyOf":rule.cardinality.fields().iter().map(|name|effective_present(name)).collect::<Vec<_>>() }));
        }
        if matches!(
            rule.cardinality,
            FieldCardinality::AtMostOne(_) | FieldCardinality::ExactlyOne(_)
        ) {
            let fields = rule.cardinality.fields();
            effects.push(json!({"not":{"anyOf":fields.iter().enumerate().flat_map(|(index,left)|fields[index+1..].iter().map(|right|json!({"allOf":[effective_present(left),effective_present(right)]}))).collect::<Vec<_>>()}}));
        }
        for constraint in rule.field_schemas {
            effects.push(effective_matches(
                constraint.field,
                node_schema(constraint.schema),
            ));
        }
        if !rule.forbid.is_empty() {
            effects.push(json!({"not":{"anyOf":rule.forbid.iter().map(|name|effective_present(name)).collect::<Vec<_>>()}}));
        }
        if !effects.is_empty() {
            constraints.push(json!({"if":condition,"then":{"allOf":effects}}));
        }
    }
    if spec.name == "storage" {
        constraints.push(json!({"oneOf":STORAGE_ACTIONS.iter().map(|(area,actions)|json!({
            "allOf":[effective_equals("area",json!(area)),{"anyOf":actions.iter().map(|action|effective_equals("action",json!(action))).collect::<Vec<_>>()}]
        })).collect::<Vec<_>>() }));
    }
    let mut schema = json!({"type":"object","additionalProperties":false,"properties":properties,"required":[tool_field]});
    if !constraints.is_empty() {
        schema["allOf"] = json!(constraints);
    }
    schema
}
// Strip presentation hints from nested branches of the discovery projection.
// The canonical per-command schema still contains the full descriptions and defaults.
fn strip_schema_annotations(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    object.remove("description");
    object.remove("default");
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        properties.values_mut().for_each(strip_schema_annotations);
    }
    for keyword in ["items", "additionalProperties", "if", "then", "else", "not"] {
        if let Some(branch) = object.get_mut(keyword) {
            strip_schema_annotations(branch);
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(branches) = object.get_mut(keyword).and_then(Value::as_array_mut) {
            branches.iter_mut().for_each(strip_schema_annotations);
        }
    }
}

fn compact_tool_schema(tool: McpTool, include_options: bool) -> Value {
    let discriminator = match tool {
        McpTool::Act => "action",
        McpTool::See => "view",
        McpTool::State => "op",
    };
    let bindings = MCP_BINDINGS
        .iter()
        .filter(|binding| binding.tool == tool)
        .collect::<Vec<_>>();
    let mut properties = Map::from_iter([
        ("session".into(), session_schema()),
        (
            discriminator.into(),
            json!({"type":"string","enum":bindings.iter().map(|binding|binding.discriminator).collect::<Vec<_>>()}),
        ),
    ]);
    let mut fields = std::collections::BTreeMap::<_, Vec<Value>>::new();
    for binding in bindings {
        let mut schema = binding_schema(binding, false);
        if let Some(bound_fields) = schema["properties"].as_object_mut() {
            for (name, schema) in std::mem::take(bound_fields) {
                if name != "session" && name != discriminator {
                    fields.entry(name).or_default().push(schema);
                }
            }
        }
    }
    for (name, schemas) in fields {
        let shared_description = schemas[0]
            .get("description")
            .cloned()
            .filter(|description| {
                schemas
                    .iter()
                    .all(|schema| schema.get("description") == Some(description))
            });
        let shared_default = schemas[0].get("default").cloned().filter(|default| {
            schemas
                .iter()
                .all(|schema| schema.get("default") == Some(default))
        });
        let mut shapes = Vec::new();
        for mut schema in schemas {
            strip_schema_annotations(&mut schema);
            if !shapes.contains(&schema) {
                shapes.push(schema);
            }
        }
        let mut schema = if shapes.len() == 1 {
            shapes.remove(0)
        } else {
            json!({"anyOf":shapes})
        };
        if let Some(description) = shared_description {
            schema["description"] = description;
        }
        if let Some(default) = shared_default {
            schema["default"] = default;
        }
        properties.insert(name, schema);
    }
    if include_options {
        properties.insert("options".into(), json!({"type":"object","additionalProperties":true,"description":"Action-specific fields; direct fields override options."}));
    }
    if tool == McpTool::Act {
        properties.insert(
            "target".into(),
            json!({
                "description":"Selector/ref shorthand or one exact semantic target strategy.",
                "anyOf":[
                    {"type":"string","minLength":1},
                    {"type":"object","additionalProperties":false,"properties":{
                        "ref":{"type":"string","pattern":"^@e[0-9]+$"},
                        "css":{"type":"string","minLength":1},
                        "role":{"type":"string","minLength":1},
                        "name":{"type":"string","minLength":1},
                        "text":{"type":"string","minLength":1},
                        "label":{"type":"string","minLength":1},
                        "testId":{"type":"string","minLength":1},
                        "exact":{"type":"boolean"},
                        "all_frames":{"type":"boolean"},
                        "deep":{"type":"boolean"}
                    },"minProperties":1}
                ]
            }),
        );
    }
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":[discriminator]})
}
fn command_variants() -> Value {
    let payload_required = NATIVE_COMMAND_SPECS
        .iter()
        .filter(|spec| prepare_native_invocation(spec.name, &json!({})).is_err())
        .map(|spec| spec.name)
        .collect::<Vec<_>>();
    json!({"type":"object","additionalProperties":false,"properties":{
        "session":session_schema(),
        "command":{"type":"string","enum":NATIVE_COMMAND_SPECS.iter().map(|spec|spec.name).collect::<Vec<_>>()},
        "payload":{"type":"object","additionalProperties":true}
    },"required":["command"],"allOf":[{
        "if":{"properties":{"command":{"enum":payload_required}},"required":["command"]},
        "then":{"required":["payload"]}
    }]})
}
pub fn mcp_tools() -> Value {
    let act = compact_tool_schema(McpTool::Act, true);
    let see = compact_tool_schema(McpTool::See, false);
    let state = compact_tool_schema(McpTool::State, true);
    let run_step = json!({"type":"object","additionalProperties":true,"properties":{
        "action":{"type":"string"},"view":{"type":"string"},"op":{"type":"string"}
    },"anyOf":[{"required":["action"]},{"required":["view"]},{"required":["op"]}]});
    let run = json!({"type":"object","additionalProperties":false,"properties":{"session":session_schema(),"steps":{"type":"array","minItems":1,"maxItems":64,"items":run_step}},"required":["steps"]});
    let screenshot = native_command_spec("screenshot").expect("screenshot command");
    let vision_properties = Map::from_iter(
        std::iter::once(("session".into(), session_schema())).chain(
            screenshot
                .fields
                .iter()
                .map(|field| (field.name.into(), field_schema(field))),
        ),
    );
    let vision = json!({"type":"object","additionalProperties":false,"properties":vision_properties,"required":[]});
    let schemas = [act, see, state, run, vision, command_variants()];
    Value::Array(MCP_TOOL_NAMES.iter().zip(schemas).map(|(name,input)|json!({"name":name,"description":match *name{"browser.act"=>"Perform one typed convenience action; observation is a separate browser.see call.","browser.see"=>"Observe typed page and inspection variants.","browser.state"=>"Manage AgentFox sessions (op=session open/list/info/close/net-check), accounts, tabs and state. Read/wait for events with op=events; read exact fields with op=capabilities or op=skill.","browser.run"=>"Run 1..64 strict act, see, or state steps serially and stop on failure; use open plus snapshot to discover in one call.","browser.vision"=>"Capture a bounded AgentFox screenshot as native PNG or JPEG image content.",_=>"Invoke a canonical AgentFox CLI/HTTP command. Look up the exact payload with browser.state op=capabilities topic=COMMAND."},"inputSchema":input})).collect())
}

#[cfg(test)]
fn schema_case(name: impl Into<String>, schema: Value, instance: Value, valid: bool) -> Value {
    json!({"name":name.into(),"schema":schema,"instance":instance,"valid":valid})
}

#[cfg(test)]
fn schema_validation_corpus() -> Value {
    let tools = mcp_tools();
    let mut cases = Vec::new();
    for spec in NATIVE_COMMAND_SPECS {
        let schema = object_schema(spec);
        let example = serde_json::from_str::<Value>(spec.example).expect("canonical example");
        cases.push(schema_case(
            format!("native-example:{}", spec.name),
            schema.clone(),
            example,
            true,
        ));
        if let Some(field) = spec.fields.iter().find(|field| {
            field.required_when == RequiredWhen::Always && field.default == DefaultValue::None
        }) {
            cases.push(schema_case(
                format!("native-missing:{}:{}", spec.name, field.name),
                schema.clone(),
                json!({}),
                false,
            ));
        }
    }
    let command_schema = tools
        .as_array()
        .expect("tools")
        .iter()
        .find(|entry| entry["name"] == "browser.command")
        .expect("browser.command schema")["inputSchema"]
        .clone();
    for explicit in [json!(null), json!(42), json!(false), json!({}), json!([])] {
        cases.push(schema_case(
            format!("mcp-command-non-string-session:{explicit}"),
            command_schema.clone(),
            json!({"session":explicit,"command":"reload"}),
            false,
        ));
    }
    for spec in NATIVE_COMMAND_SPECS {
        let example: Value = serde_json::from_str(spec.example).expect("canonical example");
        cases.push(schema_case(
            format!("mcp-command-example:{}", spec.name),
            command_schema.clone(),
            json!({"command":spec.name,"payload":example}),
            true,
        ));
        let empty_valid = prepare_native_invocation(spec.name, &json!({})).is_ok();
        cases.push(schema_case(
            format!("mcp-command-omitted-payload:{}", spec.name),
            command_schema.clone(),
            json!({"command":spec.name}),
            empty_valid,
        ));
        cases.push(schema_case(
            format!("mcp-command-empty-payload:{}", spec.name),
            command_schema.clone(),
            json!({"command":spec.name,"payload":{}}),
            true,
        ));
        cases.push(schema_case(
            format!("mcp-command-null-payload:{}", spec.name),
            command_schema.clone(),
            json!({"command":spec.name,"payload":null}),
            false,
        ));
    }
    for binding in MCP_BINDINGS {
        let tool = match binding.tool {
            McpTool::Act => "browser.act",
            McpTool::See => "browser.see",
            McpTool::State => "browser.state",
        };
        let arguments = minimal_binding_args(binding);
        let schema = tools
            .as_array()
            .expect("tools")
            .iter()
            .find(|entry| entry["name"] == tool)
            .expect("bound tool schema")["inputSchema"]
            .clone();
        cases.push(schema_case(
            format!("mcp-binding:{tool}:{}", binding.discriminator),
            schema,
            arguments,
            true,
        ));
    }
    for (tool, arguments, _runtime_valid) in [
        (
            "browser.state",
            json!({"op":"storage","action":"get"}),
            false,
        ),
        (
            "browser.state",
            json!({"op":"storage","action":"get","key":"k"}),
            true,
        ),
        (
            "browser.state",
            json!({"op":"network","action":"auth","request":"r"}),
            false,
        ),
        (
            "browser.state",
            json!({"op":"network","action":"auth","request":"r","username":"u","password":"p"}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"dom","target":"body","options":{"action":"set-html","html":"<p>x</p>"}}),
            true,
        ),
        (
            "browser.see",
            json!({"view":"find","role":"button","kind":"button","query":"save"}),
            false,
        ),
        (
            "browser.act",
            json!({"action":"click","selector":"body","options":{"selector":false}}),
            false,
        ),
        (
            "browser.act",
            json!({"action":"dom","target":"body","options":{"action":"remove","position":"append"}}),
            false,
        ),
        (
            "browser.act",
            json!({"action":"frame","options":{"target":"top"}}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"frame","options":{"selector":"top"}}),
            true,
        ),
        (
            "browser.command",
            json!({"command":"find","payload":{"kind":"text","query":"😀"}}),
            true,
        ),
        (
            "browser.command",
            json!({"command":"scroll","payload":{"amount":1.0}}),
            true,
        ),
        (
            "browser.run",
            json!({"session":"outer","steps":[{"action":"reload"},{"session":"inner","action":"click","selector":"body"}]}),
            true,
        ),
        (
            "browser.run",
            json!({"session":"","steps":[{"action":"reload"}]}),
            false,
        ),
    ] {
        let schema = tools
            .as_array()
            .expect("tools")
            .iter()
            .find(|entry| entry["name"] == tool)
            .expect("tool schema")["inputSchema"]
            .clone();
        let advertised_valid = arguments.get("session").and_then(Value::as_str) != Some("");
        cases.push(schema_case(
            format!("{tool}:{arguments}"),
            schema,
            arguments,
            advertised_valid,
        ));
    }
    for (options, valid) in [
        (json!({"account":"work"}), true),
        (json!({"account":"équipe work"}), true),
        (json!({"account":"."}), false),
        (json!({"account":".."}), false),
        (json!({"account":"../work"}), false),
        (json!({"account":"a\\b"}), false),
        (json!({"account":"a\nb"}), false),
        (json!({"account":"work\n"}), false),
        (json!({"account":"work\r"}), false),
        (json!({"account":"work\u{0085}"}), false),
        (json!({"account":""}), false),
        (json!({"account":"a".repeat(129)}), false),
        (json!({"account":null}), false),
        (
            json!({"account":"work","user_data_dir":"/tmp/profile"}),
            false,
        ),
        (json!({"user_data_dir":"/tmp/profile"}), true),
    ] {
        assert_eq!(
            prepare_native_invocation("open", &json!({"launch_options":options})).is_ok(),
            valid
        );
        assert_eq!(
            normalize_mcp_call(
                "browser.state",
                &json!({"op":"session","action":"open","launch_options":options})
            )
            .is_ok(),
            valid
        );
        cases.push(schema_case(
            format!("identity-options:{options}"),
            node_schema(&LAUNCH_NODE),
            options,
            valid,
        ));
    }
    Value::Array(cases)
}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedMcpCall {
    pub session: String,
    pub command: Option<&'static str>,
    pub payload: Value,
    pub terminal: Option<McpTerminal>,
    pub run: Vec<NormalizedMcpCall>,
    pub vision: bool,
}

#[cfg(test)]
fn external_name<'a>(binding: &'a McpBinding, native: &'a str) -> &'a str {
    binding
        .aliases
        .iter()
        .find(|alias| alias.native == native)
        .map_or(native, |alias| alias.external)
}

#[cfg(test)]
fn representative_value(node: &SchemaNode) -> Value {
    match node {
        SchemaNode::AccountName => json!("work"),
        SchemaNode::LaunchOptions => json!({}),
        SchemaNode::Scalar {
            kind: ScalarType::Any,
            ..
        } => json!({"arbitrary": [1, true, null]}),
        SchemaNode::Scalar {
            kind: ScalarType::String,
            enum_values,
            bounds,
        } => enum_values.first().map_or_else(
            || {
                json!(if bounds.min_length.unwrap_or(0) > 0 {
                    "x"
                } else {
                    ""
                })
            },
            |value| json!(value),
        ),
        SchemaNode::Scalar {
            kind: ScalarType::Boolean,
            ..
        } => json!(true),
        SchemaNode::Scalar {
            kind: ScalarType::Integer,
            bounds,
            ..
        } => json!(bounds.minimum.unwrap_or(1.0).ceil() as i64),
        SchemaNode::Scalar {
            kind: ScalarType::Number,
            bounds,
            ..
        } => json!(bounds.minimum.unwrap_or(1.0)),
        SchemaNode::Array {
            items, min_items, ..
        } => Value::Array(
            (0..min_items.unwrap_or(1))
                .map(|_| representative_value(items))
                .collect(),
        ),
        SchemaNode::Object(object) => Value::Object(
            object
                .properties
                .iter()
                .filter(|field| field.required_when == RequiredWhen::Always)
                .map(|field| (field.name.into(), representative_value(&field.schema)))
                .collect(),
        ),
        SchemaNode::OneOf(nodes) => representative_value(&nodes[0]),
    }
}

#[cfg(test)]
fn missing_cardinality_field(
    cardinality: FieldCardinality,
    payload: &Map<String, Value>,
) -> Option<&'static str> {
    match cardinality {
        FieldCardinality::AtLeastOne(fields) | FieldCardinality::ExactlyOne(fields)
            if !fields.iter().any(|name| payload.contains_key(*name)) =>
        {
            fields.first().copied()
        }
        _ => None,
    }
}

#[cfg(test)]
fn minimal_binding_args(binding: &McpBinding) -> Value {
    let discriminator = tool_discriminator(binding.tool);
    let mut arguments = Map::from_iter([(discriminator.into(), json!(binding.discriminator))]);
    let Some(command) = binding.command else {
        return Value::Object(arguments);
    };
    let spec = native_command_spec(command).expect("binding command");
    let binding_defaults = Map::from_iter(
        binding
            .defaults
            .iter()
            .filter_map(|(name, value)| default_json(*value).map(|value| ((*name).into(), value))),
    );
    let mut defaults = Map::new();
    for field in spec
        .fields
        .iter()
        .filter(|field| field.default != DefaultValue::None)
    {
        defaults.insert(
            field.name.into(),
            default_json(field.default).expect("field default"),
        );
    }
    defaults.extend(binding_defaults);
    for field in spec
        .fields
        .iter()
        .filter(|field| field.required_when == RequiredWhen::Always)
    {
        defaults
            .entry(field.name)
            .or_insert_with(|| representative_value(&field.schema));
    }
    let matching_rules = spec
        .rules
        .iter()
        .filter(|rule| rule_matches(spec, rule, &defaults))
        .collect::<Vec<_>>();
    for rule in matching_rules {
        for name in rule.require {
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == *name)
                .unwrap();
            defaults
                .entry(*name)
                .or_insert_with(|| representative_value(&field.schema));
        }
        if let Some(name) = missing_cardinality_field(rule.cardinality, &defaults) {
            let field = spec.fields.iter().find(|field| field.name == name).unwrap();
            defaults.insert(name.into(), representative_value(&field.schema));
        }
    }
    for (name, value) in &defaults {
        if name != "action" {
            arguments.insert(external_name(binding, name).into(), value.clone());
        }
    }
    let action = defaults.get("action").and_then(Value::as_str);
    for field in spec.fields.iter().filter(|field| {
        field.name != "action" && condition_matches(spec.fields, field.required_when, &defaults)
    }) {
        arguments.insert(
            external_name(binding, field.name).into(),
            defaults
                .get(field.name)
                .cloned()
                .unwrap_or_else(|| representative_value(&field.schema)),
        );
    }
    if let Some(contract) = spec
        .contracts
        .iter()
        .find(|contract| Some(contract.action) == action)
    {
        for name in contract.required {
            if defaults.contains_key(*name) {
                continue;
            }
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == *name)
                .expect("contract field");
            arguments
                .entry(external_name(binding, name))
                .or_insert_with(|| representative_value(&field.schema));
        }
    }
    Value::Object(arguments)
}

fn native_name_for_external<'a>(binding: &'a McpBinding, external: &'a str) -> &'a str {
    binding
        .aliases
        .iter()
        .find(|alias| alias.external == external)
        .map_or(external, |alias| alias.native)
}

fn binding_effective_string<'a>(
    binding: &McpBinding,
    spec: &NativeCommandSpec,
    args: &'a Map<String, Value>,
    name: &str,
    include_options: bool,
) -> Option<&'a str> {
    let options = args.get("options").and_then(Value::as_object);
    binding_effective_field(binding, spec, name, include_options).string(args, options)
}

fn binding_conditions_match(
    binding: &McpBinding,
    spec: &NativeCommandSpec,
    args: &Map<String, Value>,
    conditions: &[FieldValueCondition],
    include_options: bool,
) -> bool {
    conditions.iter().all(|condition| {
        binding_effective_string(binding, spec, args, condition.field, include_options)
            == Some(condition.value)
    })
}

fn merge_binding_payload(
    binding: &McpBinding,
    args: &Map<String, Value>,
    discriminator: &str,
) -> Result<Value, String> {
    let spec = native_command_spec(binding.command.expect("command binding")).expect("MCP command");
    let include_options = binding.tool != McpTool::See;
    for rule in spec.rules {
        let matches = binding_conditions_match(binding, spec, args, rule.when, include_options);
        if !matches {
            continue;
        }
        for name in rule.forbid {
            let field = binding_effective_field(binding, spec, name, include_options);
            let options = args.get("options").and_then(Value::as_object);
            if field.top.iter().any(|name| args.contains_key(name))
                || options.is_some_and(|options| {
                    field.options.iter().any(|name| options.contains_key(name))
                })
            {
                return Err(format!("{name} is not valid for this MCP operation"));
            }
        }
    }
    let mut payload = Map::new();
    for (name, default) in binding.defaults {
        payload.insert(
            (*name).into(),
            default_json(*default).expect("MCP binding default has a value"),
        );
    }
    if let Some(options) = args.get("options") {
        let options = options
            .as_object()
            .ok_or_else(|| "options must be an object".to_string())?;
        for (name, value) in options {
            let native = native_name_for_external(binding, name);
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == native)
                .ok_or_else(|| format!("unknown options field {name:?}"))?;
            if !value_matches(value, field) {
                return Err(format!(
                    "options field {name:?} does not match its canonical schema"
                ));
            }
            if options
                .keys()
                .any(|other| other != name && native_name_for_external(binding, other) == native)
            {
                return Err(format!(
                    "options fields contain more than one alias for {native:?}"
                ));
            }
            payload.insert(native.into(), value.clone());
        }
    }
    for (name, value) in args {
        if matches!(name.as_str(), "session" | "options") || name == discriminator {
            continue;
        }
        let native = native_name_for_external(binding, name);
        let field = spec
            .fields
            .iter()
            .find(|field| field.name == native)
            .ok_or_else(|| format!("unknown MCP field {name:?}"))?;
        if !value_matches(value, field) {
            return Err(format!(
                "MCP field {name:?} does not match its canonical schema"
            ));
        }
        if args.keys().any(|other| {
            other != name
                && !matches!(other.as_str(), "session" | "options")
                && other != discriminator
                && native_name_for_external(binding, other) == native
        }) {
            return Err(format!(
                "top-level fields contain more than one alias for {native:?}"
            ));
        }
        payload.insert(native.into(), value.clone());
    }
    let payload = Value::Object(payload);
    Ok(prepare_native_invocation(spec.name, &payload)?.payload)
}

fn normalize_act_target(
    object: &Map<String, Value>,
    action: &str,
    binding: &McpBinding,
    session: &str,
) -> Result<Option<NormalizedMcpCall>, String> {
    const TARGET_ACTIONS: &[&str] = &[
        "click", "hover", "focus", "check", "uncheck", "fill", "type", "select",
    ];
    let Some(target) = object.get("target") else {
        return Ok(None);
    };
    if !TARGET_ACTIONS.contains(&action) {
        return Ok(None);
    }

    let direct = |selector: &str| {
        let mut direct = object.clone();
        direct.remove("target");
        direct.insert("selector".into(), json!(selector));
        let payload = merge_binding_payload(binding, &direct, "action")?;
        Ok(Some(NormalizedMcpCall {
            session: session.into(),
            command: binding.command,
            payload,
            terminal: None,
            run: vec![],
            vision: false,
        }))
    };
    if let Some(selector) = target.as_str() {
        return direct(selector);
    }
    let target = target.as_object().ok_or_else(|| {
        "target must be a selector/ref string or semantic target object".to_string()
    })?;
    let strategies = ["ref", "css", "role", "text", "label", "testId"]
        .into_iter()
        .filter(|name| target.contains_key(*name))
        .collect::<Vec<_>>();
    if strategies.len() != 1 {
        return Err("target requires exactly one of ref, css, role, text, label, or testId".into());
    }
    if target.keys().any(|name| {
        !matches!(
            name.as_str(),
            "ref"
                | "css"
                | "role"
                | "name"
                | "text"
                | "label"
                | "testId"
                | "exact"
                | "all_frames"
                | "deep"
        )
    }) {
        return Err("target contains an unknown field".into());
    }
    let strategy = strategies[0];
    let query = target
        .get(strategy)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("target {strategy} must be a non-empty string"))?;
    if matches!(strategy, "ref" | "css") {
        if target.keys().any(|name| name != strategy) {
            return Err(format!(
                "target {strategy} does not accept semantic matching fields"
            ));
        }
        return direct(query);
    }
    if strategy != "role" && target.contains_key("name") {
        return Err("target name is valid only with role".into());
    }
    if object.keys().any(|name| {
        !matches!(
            name.as_str(),
            "session" | "action" | "target" | "text" | "values"
        )
    }) {
        return Err("semantic target action contains an unsupported top-level field".into());
    }
    let mut payload = Map::from_iter([
        ("action".into(), json!(action)),
        ("all_frames".into(), json!(true)),
        (
            "kind".into(),
            json!(match strategy {
                "testId" => "testid",
                value => value,
            }),
        ),
        ("query".into(), json!(query)),
    ]);
    for name in ["exact", "all_frames", "deep", "name"] {
        if let Some(value) = target.get(name) {
            payload.insert(name.into(), value.clone());
        }
    }
    if matches!(action, "fill" | "type") {
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{action} with a semantic target requires text"))?;
        payload.insert("value".into(), json!(text));
    }
    if action == "select" {
        let values = object
            .get("values")
            .ok_or_else(|| "select with a semantic target requires values".to_string())?;
        payload.insert("values".into(), values.clone());
    }
    let payload = prepare_native_invocation("find", &Value::Object(payload))?.payload;
    Ok(Some(NormalizedMcpCall {
        session: session.into(),
        command: Some("find"),
        payload,
        terminal: None,
        run: vec![],
        vision: false,
    }))
}

fn normalize_bound_tool(tool: McpTool, args: &Value) -> Result<NormalizedMcpCall, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "tool arguments must be an object".to_string())?;
    let discriminator = tool_discriminator(tool);
    let value = object
        .get(discriminator)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{discriminator} is required"))?;
    let binding = MCP_BINDINGS
        .iter()
        .find(|binding| binding.tool == tool && binding.discriminator == value)
        .ok_or_else(|| format!("unknown {discriminator} {value:?}"))?;
    let session = validate_mcp_session(object.get("session"))?;
    if tool == McpTool::Act {
        if let Some(call) = normalize_act_target(object, value, binding, &session)? {
            return Ok(call);
        }
    }
    if let Some(terminal) = binding.terminal {
        let payload = if terminal == McpTerminal::Skill {
            if object
                .keys()
                .any(|name| !matches!(name.as_str(), "session" | "op" | "action" | "section"))
            {
                return Err("skill operation has unknown fields".into());
            }
            let action = object
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("list");
            if !matches!(action, "list" | "get" | "full") {
                return Err("skill action must be list, get, or full".into());
            }
            let section = object.get("section").and_then(Value::as_str);
            if action != "get" && section.is_some() {
                return Err("skill section is available only with action get".into());
            }
            if section.is_some_and(|section| !crate::skill::SKILL_SECTIONS.contains(&section)) {
                return Err(format!(
                    "unknown skill section; choose {}",
                    crate::skill::SKILL_SECTIONS.join(", ")
                ));
            }
            json!({"action":action,"section":section})
        } else if terminal == McpTerminal::Capabilities {
            if object
                .keys()
                .any(|name| !matches!(name.as_str(), "session" | "op" | "topic"))
            {
                return Err("capabilities operation has unknown fields".into());
            }
            let topic = object.get("topic").and_then(Value::as_str);
            if object.contains_key("topic")
                && topic.is_none_or(|topic| topic.is_empty() || topic.len() > 128)
            {
                return Err("capabilities topic must be a 1..128 byte string".into());
            }
            json!({"topic":topic})
        } else {
            if object
                .keys()
                .any(|name| !matches!(name.as_str(), "session" | "op"))
            {
                return Err("terminal state operation has unknown fields".into());
            }
            json!({})
        };
        return Ok(NormalizedMcpCall {
            session: session.clone(),
            command: None,
            payload,
            terminal: Some(terminal),
            run: vec![],
            vision: false,
        });
    }
    let payload = merge_binding_payload(binding, object, discriminator)?;
    Ok(NormalizedMcpCall {
        session,
        command: binding.command,
        payload,
        terminal: None,
        run: vec![],
        vision: false,
    })
}

pub fn normalize_mcp_call(tool: &str, args: &Value) -> Result<NormalizedMcpCall, String> {
    match tool {
        "browser.act" => normalize_bound_tool(McpTool::Act, args),
        "browser.see" => normalize_bound_tool(McpTool::See, args),
        "browser.state" => normalize_bound_tool(McpTool::State, args),
        "browser.run" => {
            let object = args
                .as_object()
                .ok_or_else(|| "tool arguments must be an object".to_string())?;
            if object
                .keys()
                .any(|name| !matches!(name.as_str(), "session" | "steps"))
            {
                return Err("browser.run has unknown fields".into());
            }
            let steps = object
                .get("steps")
                .and_then(Value::as_array)
                .ok_or_else(|| "steps is required".to_string())?;
            if !(1..=64).contains(&steps.len()) {
                return Err("steps must contain 1..64 act, see, or state inputs".into());
            }
            let inherited = object
                .get("session")
                .map(|value| validate_mcp_session(Some(value)))
                .transpose()?;
            let mut run = Vec::with_capacity(steps.len());
            for step in steps {
                let mut step = step
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "every step must be an object".to_string())?;
                if let Some(session) = inherited.as_deref() {
                    step.entry("session").or_insert_with(|| json!(session));
                }
                if step.contains_key("view") && step.contains_key("op") {
                    return Err("a browser.run step cannot have both view and op".into());
                }
                let tool = if step.contains_key("view") {
                    McpTool::See
                } else if step.contains_key("op") {
                    McpTool::State
                } else {
                    McpTool::Act
                };
                run.push(normalize_bound_tool(tool, &Value::Object(step))?);
            }
            Ok(NormalizedMcpCall {
                session: inherited.unwrap_or_else(|| "default".into()),
                command: None,
                payload: json!({}),
                terminal: None,
                run,
                vision: false,
            })
        }
        "browser.vision" => {
            let object = args
                .as_object()
                .ok_or_else(|| "tool arguments must be an object".to_string())?;
            if object.keys().any(|name| {
                !matches!(
                    name.as_str(),
                    "session" | "path" | "full" | "selector" | "format" | "quality"
                )
            }) {
                return Err("browser.vision has unknown fields".into());
            }
            let session = validate_mcp_session(object.get("session"))?;
            let mut payload = json!({"format":"png"});
            for name in ["path", "full", "selector", "format", "quality"] {
                if let Some(value) = object.get(name) {
                    payload[name] = value.clone();
                }
            }
            let payload = prepare_native_invocation("screenshot", &payload)?.payload;
            Ok(NormalizedMcpCall {
                session,
                command: Some("screenshot"),
                payload,
                terminal: None,
                run: vec![],
                vision: true,
            })
        }
        "browser.command" => {
            let object = args
                .as_object()
                .ok_or_else(|| "tool arguments must be an object".to_string())?;
            if object
                .keys()
                .any(|name| !matches!(name.as_str(), "session" | "command" | "payload"))
            {
                return Err("browser.command has unknown fields".into());
            }
            let command = object
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| "command is required".to_string())?;
            let spec = native_command_spec(command)
                .ok_or_else(|| format!("unknown registered daemon command {command:?}"))?;
            let payload = object.get("payload").cloned().unwrap_or_else(|| json!({}));
            let payload = prepare_native_invocation(command, &payload)?.payload;
            let session = validate_mcp_session(object.get("session"))?;
            Ok(NormalizedMcpCall {
                session,
                command: Some(spec.name),
                payload,
                terminal: None,
                run: vec![],
                vision: false,
            })
        }
        _ => Err(format!("unknown tool {tool:?}")),
    }
}

mod help;

#[cfg(test)]
pub(super) use help::family_actions;
#[cfg(test)]
pub use help::registered_examples;
pub(crate) use help::{bash_completion, valid_help_action};
pub use help::{help, manifest};

#[cfg(test)]
mod tests;
