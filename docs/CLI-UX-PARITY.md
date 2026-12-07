# Kanto CLI/TUI interaction and design

Kanto's interactive CLI should provide practical usability comparable to OpenCode v2 while exposing Kanto bots, projects, chats and multiple retained tabs. Rust frontend/backend boundaries and real operation authority remain mandatory.

## Product stance

The CLI targets **feature and behavior parity with the web/app, not layout parity**. Start with OpenCode v2's terminal-native structure, then expose every Kanto capability using appropriate commands, searchable pickers, contextual menus and workspace views. Do not paste the graphical toolbar or Project/Branch/Worktree strip into terminal rows. Moving a control off the composer must not remove its capability or discoverability.

The CLI is the Kanto web/app experience translated into terminal terms, following OpenCode's overall shape with Crush-like personality. Preserve the same chat, project, bot, model/access, attachment and chat-local workbench concepts and real backend behavior; adapt interactions to terminal cells and keyboard navigation. Do not turn it into a separate administration product or mechanically reproduce phone gestures, pixel geometry or every graphical control. The conversation stays primary, with retained chat tabs and contextual tools rather than management forms.

It is a full Kanto frontend, not only chat: **Editor, files, Terminal and Subagents must be usable inside it**, with bots/projects/chats integrated into the same workflow. Reuse typed backend APIs and nonvisual Rust state where appropriate; do not shell out to a different frontend or duplicate backend filesystem/permission logic. Git has no view for now; use it in the Terminal or ask the agent. A user-configured external editor may remain optional, not the only editing capability. Start chat-focused; explicitly open a retained chat-local workbench with Editor/Terminal/Subagents tabs, wide split/full-focus narrow modes, real dirty-buffer handling and scoped terminals. Bots/projects/chats use searchable contextual navigation rather than permanent management forms.

OpenCode is the reference for usability, not a visual identity to reproduce: Kanto should not feel like a literal OpenCode copy. Crush is an additional visual/interaction reference only. Neither replaces Rust/Ratatui, Kanto's backend or Kanto's authority model.

## Visual design

### Palette, surfaces and chrome

- Shared neutral charcoal: canvas `#17191e`, pane `#202329`, user/composer `#292c33`, selected `#3a3e48`, restrained lavender `#baabed`. Monospaced terminal cells and high-contrast text; NO_COLOR retains selection/focus without RGB.
- One global retained-chat strip above all panes. Filled active tabs, no per-tab outlines or literal pipes. User messages have one visual blank row above/below, a shaded surface with no decorative edge stripe and no “You” header; original source/copy remains unchanged. Role identity, multiline/Unicode paging and reading anchors are preserved: this is presentation only, not removal of user-message metadata.
- Compact composer pinned to the bottom of the pane, with retained multiline editing, a dim `›` marker and a plain shaded surface without a left stripe; the input cursor keeps focus feedback. Nothing is drawn below it. Quiet metadata on one status line (agent and model, access); real errors, uncertain writes/admissions, omissions and attachments show as one line directly above the composer.
- True square pane/Search borders. Compact left Bots/Projects/Chats navigation and selected names; no Navigation/Close header, project breadcrumb or metadata dump. Keyboard Back, scoped query/pick custody and modal precedence remain functional.
- **Kanto's right side is its own chat-local Workspace**, not OpenCode's Context/token/cost sidebar: Terminal, Editor and Subagents. Real file/session/worker state, useful selected-source preview and explicit effects; never hardcoded sample results.
- Vim-style NORMAL/INSERT/VISUAL interaction belongs to retained file buffers. Cursor/selection and local mode status reflect actual behavior. Terminal INPUT passes keys to the shell; NAVIGATION is separate. Read-only review panes do not claim editable buffers. This is not an embedded Vim runtime or a promise of every Vim command/plugin.
- Preserve flowing assistant/tool content, exact selected-source custody, unsaved buffers/Undo/IME, drafts/pins/attachments and unknown effects. Tiny/narrow layout changes never grant authority or retarget a resource.

### Edge-to-edge surfaces and tab status

Stretch the composer and sent user-message backgrounds to both **inner chat-pane
edges**, not into a border, navigation rail or workspace. Keep existing text
padding, wrapping widths, input cursor, vertical spacing and centered home
content. Sent messages keep no author/model toolbar; the composer retains its
current model/access row. Assistant/tool surfaces do not become full-width cards.
Use `▶` for starting/live work and `✓` only for an observed successful durable
run ending. Dirty state retains `•`; unconfirmed operations, reader loss without
settlement and unsuccessful endings remain `!`, never success. A stream `Done`
frame, idle chat or loaded history alone is not completion evidence.

### Headerless reasoning

Do not add a “Thinking” heading, disclosure arrow or replacement label above
received reasoning. Keep the existing muted body and source intact. Collapsed
reasoning adds no empty row; Ctrl+T and the command picker still reveal/hide the
retained text. Streaming, exact copy, history/replay and incomplete-source
warnings keep their existing semantics.

### Borders and footer

Clear pane-separating lines are required: Chat/Workspace outlines, Files/editor dividers, section separators and focused-pane emphasis. OpenCode-first does not mean borderless workspaces. Keep hint lines out of the chat, and reserve the line above the composer for meaningful notices/errors/attachments rather than persistent reading prose.

### Styling principles

The default theme is expressive, not a subdued default with all personality hidden behind an optional theme.

- Keep OpenCode's spatial structure: generous real padding, quiet dark canvas, readable transcript with a restrained reasoning/response hierarchy, persistent top tabs, compact padded composer pinned at the bottom with nothing below it, keyboard-first navigation and optional context sidebar.
- Add Crush-like personality by default: violet/magenta accents, strong selected rows and focus rails, cyan tool headings, expressive but concise status icons, and vivid readable syntax/diffs. Color communicates role/state; pair it with labels/icons rather than color alone. Neutral body text stays high-contrast, not low-contrast grey.
- Reserve gradients/decorative treatment for small branding or accents. Do not copy a huge persistent logo sidebar, fill every panel with borders, make all text colorful, or add incessant animation. Allow a subdued theme and reduced-motion/terminal-color fallbacks without making the default lifeless.
- Preserve Kanto's existing independent stats/context visibility preferences (default OFF); expressive styling does not authorize fabricated metrics or force a metrics sidebar.

Where these differ from the palette and chrome rules above (restrained lavender accent, no decorative edge stripes on user messages or the composer), the rules above win.

## Navigation and focus

### Pane focus versus workspace views

Ctrl+H/L or Ctrl+Left/Right moves focus between the open left sidebar, chat and
right workspace, without wrapping, opening/closing panes, editing text or
changing sections. Ctrl+Shift+H/L or Ctrl+Shift+Left/Right selects the
previous/next right-workspace section; it is not a resize binding. F6/Shift+F6
also selects next/previous sections. Narrow layouts show the focused retained
surface; resizing never steals focus. Modal forms and terminal INPUT retain their
keys. Ctrl+Shift+PageUp/PageDown adjusts workspace width; Ctrl+Backspace is
left-navigation history Back. Use the explicit **Hide workspace** command to close
its view, not a focus key.

### Left navigation sidebar

Kanto provides a real left Bots → Projects → Chats sidebar, separate from the
right chat workspace and distinct from the centered navigation picker.

The sidebar toggles from a top-left `[≡]` mouse button, the shared **Ctrl+B** TUI
binding and `/sidebar` (`/bots`, `/projects`, `/chats` open a section).
Wide terminals reserve a quiet left rail without dimming chat or workspace.
At widths below 110 cells (or fewer than 10 body rows), focused navigation becomes
a bounded full-body surface with Close/Back; choosing a chat/bot closes it.
Moving focus away hides only the narrow presentation, keeping the rail open and
its query retained. Resizing does not automatically grab focus.
The wide rail is 26–32 cells (`width / 5`, clamped); the closed shell retains its
normal body sizing with only five top-tab cells reserved for the button.
Tiny views clamp controls and refuse Enter on an invisible result list.

Typing searches only while navigation owns focus. ↑/↓ and Enter select;
F6/Shift+F6 cycles navigation sections; Ctrl+Backspace returns through navigation
Back, and Ctrl+Down explicitly reads the next bounded chat page. Ctrl+Right/L
focuses chat without closing the rail; Ctrl+Left/H from chat focuses the open
rail. Ctrl+Shift+arrows/H/L is reserved for the right workspace and does not
change the left catalog. Tab returns to the actual composer while leaving the
wide rail open; F8 focuses navigation/prompt.
Clicking chat/workspace releases navigation focus. There is no Alt-based Back/section,
paging or workspace-resize binding. Plain arrows and h/l keep their
editing/selection roles. Ctrl+arrow hints are primary: Zellij's default preset
also intercepts Ctrl+H, and legacy terminals may encode it as Backspace; Kanto
never treats unmodified Backspace as pane navigation. H/L and shifted H/L aliases work when
forwarded with distinct modifiers; Ctrl+Shift+arrows is the alternative when a
terminal cannot distinguish shifted control letters. Kanto does not change Zellij
configuration. F5 explicitly refreshes;
loading, offline, unauthorized and empty results are not fabricated catalogs.
Modal command/model/agent, copy, confirmation and settings surfaces stay above
navigation and consume input first, including clicks on the background button.

A separate sidebar owner reuses the existing `Palette` query/catalog/search and
captured-pick implementation, not another backend/catalog store. Typed reads
remain selected-runtime/principal/session-epoch/tab/selection/chat scoped;
query/scope and painted-row generations reject stale replies and clicks.
Bot-thread completions have a separate retained read owner and navigation
selection generation. Wide chat choices refresh against the new exact retained
owner. Projects browse `ChatGroup::Project/All/Unassigned`; they never change a
dirty composer's project or model/access/attachment pins. Retained editor/Undo,
reading anchors, runs, unknown admissions and workbench buffers/terminals remain
with their existing owners. Sidebar and workspace poll/render share the same
remaining-rectangle calculation; pane borders and composer/footer
padding are unchanged.

Crossterm mouse capture enters/exits with the owned raw/alternate-screen/
bracketed-paste lifecycle, including partial enter and failed restoration paths.
Sidebar catalogs reread on explicit section/Back/refresh or exact
owner transitions; bounded query/selection retention does not imply a second
catalog cache or unlimited page append.

## Workspace

### Dust-inspired explorer and embedded terminal

The reference for the **right-hand file explorer and terminal** is the
`dust-editor` project's explorer/terminal renderers and defaults. It does not
replace Kanto's global Bots/Projects/Chats rail or stripe-free chat surfaces.
Preserve the charcoal palette, square outer workspace and retained per-file
Vim/Undo state.

- Files is a lazy expandable tree, not a flat directory picker. Its sticky
  **Files** header is the functional root row, not stacked title/project-ID/`/`
  labels. Use folder disclosure chevrons and two-cell indentation, without branch
  art, file bullets or redundant trailing slashes. Never render the internal
  project ID as a name; the existing workspace title supplies project context.
  Default tree width is 28 columns (clamped to 28–60), leaving more editor room.
  Keep whole-row selection stronger only while focused, and quiet retained
  selection otherwise. Routine selected-path detail appears only while exploring;
  unavailable/error/omission/page facts remain visible. Directories-first ordering
  and the single editor divider remain. Each authorized direct-child page retains its own revision, cursor,
  pending identity and omission/error facts. Left/h collapses or selects parent;
  Right/l expands or selects a child; Enter toggles/open, Home returns root,
  r refreshes, m fetches the selected directory's next page. No frontend disk walk.
- F12 opens/focuses the existing terminal dock below Editor, or returns focus to
  the editor without hiding/stopping it. Shift+F12 hides the dock. Standalone
  Terminal and the dock use the **same session owner**. The terminal has one
  header/divider, its acknowledged cell grid and one status row. Ctrl+Shift+Up/Down
  adjusts dock height outside INPUT/forms; INPUT forwards those keys to the shell.
  Tiny layouts show the focused surface rather than overlapping two panes.
- F9 opens the language menu: hover, completion preview, same-document definitions,
  symbols, diagnostics and formatting preview. Enter selects/previews; a second
  Enter asks the backend to validate edits. Only a fresh **a** after the validated
  preview is painted applies one unsaved Buffer transaction. Undo restores source;
  Save is still separate. Ctrl+F8 owns explicit discard/reopen.
- Tree-sitter grammars and LSP processes/protocol stay on the selected backend.
  Grammar IDs cover Rust, JS/JSX, TS/TSX, JSON, Python, Go, C and C++. Frontends
  choose IDs and render exact-revision UTF-8 spans; they contain no grammar or
  server process. An empty server ID resolves exactly one compatible trusted
  backend registration. Installed-server setup is documented in
  [the runtime LSP guide](../backend/runtime/src/integrations/lsp/README.md).
- Current limits are explicit: definitions cannot jump across separately
  synchronized documents; unversioned push diagnostics, snippets, rename,
  multi-file edits and automatic live diagnostics are not claimed. Unsupported
  completion items are inspectable but cannot apply; literal plain-text dollar
  syntax is preserved. Missing/ambiguous servers and unsupported capabilities
  remain visible errors/unavailable states, not fabricated intelligence.

### Workspace keys and boundaries

- Open `/editor`, `/terminal` or `/subagents`; Ctrl+H/L or Ctrl+Left/Right moves focus across open sidebar/chat/workspace panes. Ctrl+Shift+H/L or Ctrl+Shift+Left/Right moves backward/forward through Terminal / Editor / Subagents inside the focused workspace; F6/Shift+F6 does the same. F10 changes chat/workspace focus. Focus keys never hide the workspace; use **Hide workspace** in the command picker. Ctrl+Shift+PageUp/PageDown resizes its width. Focused forms own input first; terminal INPUT retains its shell keys. Ctrl+PageUp/PageDown switches retained global chats. Ctrl+Tab switches file or terminal-session tabs. F4 selects the model from chat/navigation; `/models` and the command picker remain available. Terminal F4 retains its existing scoped Stop action.
- Files open in PLAIN by default. With saved Vim mode enabled they open in NORMAL: `i/a/I/A`, `o/O` enter INSERT; Escape returns NORMAL. `v/V` start character/line VISUAL. Motions include `hjkl`, arrows, `0/$`, Home/End, PageUp/PageDown, `gg/G`, `w/b/e`; leading counts are bounded at 999. `x`, `dd`, `yy`, visual `y/d/x`, `p/P`, `u` and Ctrl+R operate on the retained shared buffer/local register. A local yank is not a system clipboard write.
- Ctrl+S / `:w` uses the existing revision-checked save; F8 / `:q` closes only a safe clean file. Pending/unknown saves block edits, Undo and replace-all; F3 reconciles instead of replaying a write. Ctrl+F retains Find/replace; Ctrl+E switches Files/editor; F7 opens an authorized relative path. Escape and F8 are not stolen by an unfocused wide navigation rail.
- This is a bounded Vim-style grammar, not full Vim: no general operator-motion commands/text objects, dot repeat, macros, named/global registers, visual block, plugins or arbitrary Ex/shell commands. Undo remains one shared-engine transaction per input event, not a grouped INSERT session. No physical terminal IME/preedit bridge is claimed.
- Terminal INPUT forwards ordinary shell keys, including Escape, Ctrl+B, Ctrl+H/L and Ctrl+Left/Right (also Ctrl+Shift+H/L, Ctrl+Shift+Left/Right and Ctrl+Shift+PageUp/PageDown). Ctrl+backslash then Ctrl+N enters NAVIGATION; `i`/Enter returns INPUT without typing that mode key. F2/F3/F4 retain explicit start/reconcile/stop ownership, F5 creates a local session tab, F6 changes workspace section, F10 changes focus. Use F10 before Ctrl+B to toggle left navigation from a terminal. Unfinished prefixes remain queued for their original session across focus/chat/modal/resize transfers.
- Configurable Ctrl+Shift routing remains outstanding. Saved Vim opt-in/plain defaults and Settings > `KANTO_EDITOR` > built-in editor precedence are implemented.
- Editor Ctrl+C and Subagents `y` request exact selected/captured source through the bounded OSC52 adapter. No render-triggered copy, gutter/soft-wrap text, implicit system yank or truncated payload; terminal permission still determines physical clipboard delivery.
- Subagents shows observed hierarchy and public output only. `s` arms an identity-bound stop confirmation; a fresh `y` confirms. A receipt is not physical settlement. Existing unsupported LSP/device capabilities remain explicitly unavailable.

## Tool and transcript presentation

Tool presentation follows OpenCode's actual tool flow rather than a card-heavy, web-inspired treatment; the outer pane borders, footer and composer spacing are unchanged.

Keep assistant Markdown flowing between calls. Successful read/search/list/fetch/delegation/other exploration is quiet by default, with explicit expansion/inspection retaining the full captured result. Writes, edits and commands remain inline expanded in Compact mode: low-contrast inset source/output with a small semantic header, numbered source and wide side-by-side / narrow unified diffs. Avoid rounded per-tool frames, repeated Command/Output/Source labels and a status/duration dashboard on every successful call. Errors, unknown effects, partial published changes and capture omissions stay visible. Keep the exact selected-call/source copy chooser and immutable authority/revision custody; never replace them with an ambiguous global copy hint. Do not invent OpenCode-only capabilities to imitate a screenshot.

Syntax uses authorized captured evidence when available, not guessed highlighting. Expanded reads show line-numbered captured text, not a clipped preview or raw result dump.

This applies to writes/edits, command/search/list/fetch/delegate/ledger and other results, not only reads. Single-file write/edit cards merge the tool header with the captured source/diff; multi-file edits identify every full path. Render structured results as meaningful fields, matches, entries and supervisor facts—not argument/result JSON envelopes. JSON file contents are still code. Original data remains under explicit inspection/copy; failed/unknown effects, missing before-state, capture omissions and incomplete structured output remain explicit.

F11 focuses a visible tool; ↑/↓ selects a call; Enter toggles it. Only that call advertises `c copy…`. `c` opens a source chooser naming its exact after/before file, recorded output or original arguments; Enter requests that selected source. No fallback to the first or latest call, including repeated writes to the same path. Changing the original revision/tab or missing source rejects copy rather than guessing. Clipboard delivery is terminal-permission-dependent and never claimed confirmed.

## Required scope

1. **Visual shell:** sparse home vs active-session layouts, deliberate outer/inner padding and transcript column width, restrained separators, readable hierarchy, compact bottom composer; no full-width debug header standing in for the reference design.
2. **Input/DX:** Unicode-aware multiline prompt editing, retained Undo/cursor/history, robust bracketed paste, keyboard-first command palette and slash filtering, model/agent/effort/account selection, file/range context search, external-editor integration, discoverable help, clear pending/cancel/reconnect behavior. Do not equate prompt Undo with reverting files/run history.
3. **Real tool/transcript presentation:** verify actual reference screenshots of read/search/command/write/edit/diff/subagent and error/cancel/running states. Rich bounded output, real before/after evidence, useful expansion and copy/navigation, readable Markdown/code, independent reasoning visibility and stable reading anchors. No invented tool success, metrics, missing-before-as-empty or today's-file-as-historical-evidence.
4. **Tabs:** retained per-tab draft/editor state, transcript/scroll/disclosures/model/access/project intent, status and attention indicators, explicit new/switch/close/reopen and keyboard navigation. Background events and receipts update their captured owner, never the selected tab. No account/runtime crossing or silent dirty eviction. Persist safe intent only with fresh authorization on restore.
5. **Kanto extension:** bots/projects/chats belong in coherent navigation/pickers/context, not an always-visible management dashboard. Show their real backend state; retain access policy, immutable run settings and permission clarity. Multiple tabs are first-class, not multiple cloned backend/application owners.
6. **CLI consistency:** practical launch/resume/context workflows, useful help/errors, predictable noninteractive stdin/stdout/structured output and exit behavior. Preserve automation compatibility deliberately; don't hide unsupported capabilities behind attractive fake UI.
7. **Validation:** source/reducer tests plus real terminal screenshots at fixed dimensions, input-driven scenarios, long-output/Unicode/resize tests and backend contract fixtures. All Kanto Rust builds/tests remain VPS-only.

## Current state

The `frontends/cli` TUI (`src/tui.rs` and its `tui/` modules) owns retained chat sessions, real scoped runtime completions and mounted terminal-native pickers/workspace leaves. The shell has a compact composer pinned to the bottom, padded conversation blocks, rendered Markdown with preserved raw source, and discoverable workspace commands. Ctrl+P opens commands; Shift+Tab selects an agent; Ctrl+T controls thinking without collapsing answers/tools.

Feature parity with the web/app is not complete. Advanced model settings are mounted through `/model-options` with typed load/save and capability-selected fields; broader feature, physical-input and packaging acceptance remain incomplete.

## Implementation and validation rules

Keep the existing Cargo workspace, Rust CLI/Ratatui and typed backend clients. OpenCode is the interaction/visual reference, not a replacement backend or permission model. No TypeScript/OpenTUI production adoption implied. Tailwind applies to graphical surfaces, not Ratatui cell styling. The graphical frontends' behavior is not silently rewritten to implement the CLI keymap. Snapshot/file undo, steering/queueing, shell actions and permission dialogs require actual backend capabilities; missing support is tracked and implemented or visibly unavailable, never simulated.

Visual review uses real terminal rendering at matching dimensions. An ANSI/ASCII text dump is a diagnostic, not visual review, and a palette-only repaint is not this design. New visuals need user review before they count as approved. Fake-process/loopback tests and synthetic-state terminal captures do not establish installed real-server, physical Zellij/input/clipboard behavior; no installation, deployment or live registry mutation is implicit.
