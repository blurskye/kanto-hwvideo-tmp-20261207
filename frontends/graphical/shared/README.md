# Shared UI (kanto-ui)

The Dioxus UI of the web app, with a wide layout and a phone layout.
`KantoBotApp` renders it. See
[Architecture](../../../docs/ARCHITECTURE.md) for the folder layout.

## Keyboard shortcuts

`kanto_frontend_shared::commands::shortcuts` holds the shortcut names and their
default keys. The shared UI resolves platform modifiers. Inside text fields most
global shortcuts are off. Closing the top panel, stopping a run and folding tool
calls still work. The command palette and `/settings/shortcuts` list them all.

- `Ctrl/Cmd+K`: commands
- `Ctrl/Cmd+Shift+O`: new chat
- `Ctrl/Cmd+F`: search
- `Ctrl/Cmd+B`: sidebar
- `Ctrl/Cmd+Shift+M`: model
- `Ctrl/Cmd+Shift+A`: Main agent
- `Ctrl/Cmd+Shift+T`: thinking picker
- `Ctrl/Cmd+,`: settings
- `Ctrl/Cmd+/`: shortcut help
- `Ctrl/Cmd+O`: tools
- `Ctrl/Cmd+T`: reasoning
- `Ctrl/Cmd+Shift+C`: copy the latest final response
- `Escape`: close the top panel, then stop an active run

## Styling

Use Tailwind utility classes in RSX. Edit `input.css` and the UI sources.
Do not edit `assets/tailwind.css`, which is generated.

The web app's `Dioxus.toml` sets `tailwind_input` and `tailwind_output`. A build
or `dx serve` downloads the standalone Tailwind CLI and regenerates the sheet
from `input.css`, scanning `./src/**/*.{rs,html}`. No npm step is involved. Run a
web build to refresh the sheet.

Design tokens and resets belong to the appearance feature. Feature styles stay
with their feature, and repeated pieces belong in primitives.

## Rule

Do not add backend code here. The web app passes in the client and platform
interfaces. The UI renders through the browser DOM. There is no Blitz fallback.
