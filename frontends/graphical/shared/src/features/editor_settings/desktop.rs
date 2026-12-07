//! Wide Editor & terminal page: everything saves as soon as it changes;
//! one language's server opens as its own page.
use super::*;
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::settings::kit::{
        DetailAction, DetailPage, SkAddRow, SkCard, SkField, SkIcon, SkPage, SkRow, SkSaved,
        SkSection, SkSwitch,
    },
};
use kanto_contracts::configuration::same_application_language;

/// Editors offered by name. The known graphical ones open with `--wait`, so
/// Kanto waits for the file to close.
const EDITORS: [(&str, &str); 4] = [
    ("builtin", "Built-in"),
    ("code", "VS Code"),
    ("zed", "Zed"),
    ("custom", "Custom…"),
];

/// Language ids as the language servers name them, the name shown, and the
/// usual server for each.
pub(super) const LANGUAGES: [(&str, &str, &str); 24] = [
    ("typescript", "TypeScript", "typescript-language-server"),
    ("javascript", "JavaScript", "typescript-language-server"),
    ("python", "Python", "pyright"),
    ("rust", "Rust", "rust-analyzer"),
    ("go", "Go", "gopls"),
    ("c", "C", "clangd"),
    ("cpp", "C++", "clangd"),
    ("java", "Java", "jdtls"),
    ("kotlin", "Kotlin", "kotlin-language-server"),
    ("swift", "Swift", "sourcekit-lsp"),
    ("ruby", "Ruby", "solargraph"),
    ("php", "PHP", "intelephense"),
    ("csharp", "C#", "omnisharp"),
    ("lua", "Lua", "lua-language-server"),
    ("zig", "Zig", "zls"),
    ("haskell", "Haskell", "haskell-language-server"),
    ("elixir", "Elixir", "elixir-ls"),
    ("svelte", "Svelte", "svelteserver"),
    ("html", "HTML", "vscode-html-language-server"),
    ("css", "CSS", "vscode-css-language-server"),
    ("json", "JSON", "vscode-json-language-server"),
    ("yaml", "YAML", "yaml-language-server"),
    ("markdown", "Markdown", "marksman"),
    ("sql", "SQL", "sqls"),
];

/// The name a language row is shown with.
pub(super) fn language_name(id: &str) -> String {
    LANGUAGES
        .iter()
        .find(|(known, _, _)| known.eq_ignore_ascii_case(id))
        .map(|(_, name, _)| (*name).to_owned())
        .unwrap_or_else(|| id.to_owned())
}

fn usual_server(id: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|(known, _, _)| known.eq_ignore_ascii_case(id))
        .map(|(_, _, server)| *server)
}

/// Which editor menu entry the saved editor is.
pub(super) fn editor_kind(editor: Option<&EditorCommand>) -> &'static str {
    match editor {
        None => "builtin",
        Some(command) if matches!(command.arguments.as_slice(), [arg] if arg == "--wait") => {
            match command.executable.as_str() {
                "code" => "code",
                "zed" => "zed",
                _ => "custom",
            }
        }
        Some(_) => "custom",
    }
}

/// Arguments as one line; saved back split on spaces.
fn args_line(command: Option<&EditorCommand>) -> String {
    command.map(|c| c.arguments.join(" ")).unwrap_or_default()
}

fn to_args(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

/// The program with the arguments it had. An empty program clears it.
fn with_program(was: Option<&EditorCommand>, program: String) -> Option<EditorCommand> {
    (!program.is_empty()).then(|| EditorCommand {
        executable: program,
        arguments: was.map(|c| c.arguments.clone()).unwrap_or_default(),
    })
}

type Edit = Box<dyn FnOnce(&mut EditorPreferences)>;

#[component]
pub(super) fn EditorPage(
    draft: Signal<Option<Draft>>,
    current: bool,
    servers: Servers,
    on_setup: Callback<KnownLspServer>,
    // Saves the form; `Some` saves only the Vim switch.
    on_save: Callback<Option<bool>>,
    actions: Element,
    show_actions: bool,
) -> Element {
    let mut draft = draft;
    let mut language = use_signal(|| None::<usize>);
    let mut tick = use_signal(|| false);
    let mut seen = use_signal(|| None::<i64>);
    let notices = crate::features::notice::use_notices();
    // A quiet Saved tick each time a save lands.
    use_effect(move || {
        let Some(revision) = draft.read().as_ref().map(|d| d.base.revision) else {
            return;
        };
        let before = *seen.peek();
        if before == Some(revision) {
            return;
        }
        seen.set(Some(revision));
        if before.is_some_and(|before| before < revision) {
            tick.set(true);
            spawn(async move {
                futures_timer::Delay::new(std::time::Duration::from_millis(1600)).await;
                tick.set(false);
            });
        }
    });
    let Some(value) = draft() else {
        return rsx! {};
    };
    let blocked = !current || value.pending || value.composing;
    let saved = value.base.preferences.editor.clone();
    let kind = editor_kind(saved.external_editor.as_ref());
    let mut edit = move |change: Edit| {
        draft.with_mut(|d| {
            if let Some(d) = d {
                change(&mut d.value);
                d.edited();
            }
        });
        on_save.call(None);
    };
    if let Some(index) = language() {
        return rsx! {
            style { dangerous_inner_html: crate::features::permissions_settings::TOOLS_CSS }
            LanguagePage { key: "{index}", index, blocked, rows: value.value.language_servers.clone(), saved: tick(),
                on_close: move |_| language.set(None),
                on_save: move |(rows, close): (Vec<LanguageServerChoice>, bool)| {
                    if close { language.set(None); }
                    edit(Box::new(move |v| v.language_servers = rows));
                } }
        };
    }
    let options: Vec<DropdownOption> = EDITORS
        .iter()
        .map(|(value, label)| DropdownOption {
            value: (*value).to_owned(),
            label: (*label).to_owned(),
        })
        .collect();
    let program = saved
        .external_editor
        .as_ref()
        .map(|c| c.executable.clone())
        .unwrap_or_default();
    let editor_args = args_line(saved.external_editor.as_ref());
    let editor_was = saved.external_editor.clone();
    let shell = saved
        .shell
        .as_ref()
        .map(|c| c.executable.clone())
        .unwrap_or_default();
    let shell_args = args_line(saved.shell.as_ref());
    let shell_was = saved.shell.clone();
    let no_shell = saved.shell.is_none();
    let vim = saved.vim_mode;
    let count = value.value.language_servers.len();
    rsx! {
        style { dangerous_inner_html: crate::features::permissions_settings::TOOLS_CSS }
        SkPage { label: "Editor and terminal",
            if !current { p { class: "sk-alert", role: "alert", "The machine changed. Your edits weren't applied." } }
            if show_actions { div { {actions} } }
            SkSection { title: "Editor", actions: rsx! { SkSaved { on: tick() } },
                SkCard {
                    SkRow { title: "Editor", icon: "edit",
                        end: rsx! { div { class: "sk-control-narrow",
                            Dropdown { aria_label: "Editor", value: kind.to_owned(), options, disabled: blocked,
                                on_change: move |picked: String| {
                                    if blocked { return; }
                                    match picked.as_str() {
                                        "custom" => if kind != "custom" {
                                            edit(Box::new(|v| v.external_editor = Some(EditorCommand { executable: "editor".into(), arguments: Vec::new() })));
                                        },
                                        "builtin" => edit(Box::new(|v| v.external_editor = None)),
                                        name => {
                                            let name = name.to_owned();
                                            edit(Box::new(move |v| v.external_editor = Some(EditorCommand { executable: name, arguments: vec!["--wait".into()] })));
                                        }
                                    }
                                } }
                        } }
                    }
                    SkRow { title: "Vim keys", icon: "keyboard",
                        end: rsx! { SkSwitch { label: "Vim keys", value: vim, disabled: blocked, on_change: move |on: bool| on_save.call(Some(on)) } }
                    }
                }
                if kind == "custom" {
                    div { class: "sk-form",
                        SkField { label: "Program",
                            SaveInput { key: "{program}", label: "Editor program", placeholder: "code", value: program.clone(), disabled: blocked,
                                on_save: move |next: String| {
                                    let command = with_program(editor_was.as_ref(), next);
                                    if command.as_ref().is_some_and(|c| !c.valid()) { notices.show("That program can't be used."); return; }
                                    edit(Box::new(move |v| v.external_editor = command));
                                } }
                        }
                        SkField { label: "Arguments", hint: "Graphical editors need a wait option",
                            SaveInput { key: "{editor_args}", label: "Editor arguments", placeholder: "--wait", value: editor_args.clone(), disabled: blocked,
                                on_save: move |next: String| {
                                    let args = to_args(&next);
                                    if args.len() > 32 { notices.show("Use at most 32 arguments."); return; }
                                    edit(Box::new(move |v| if let Some(c) = v.external_editor.as_mut() { c.arguments = args; }));
                                } }
                        }
                    }
                }
            }
            SkSection { title: "Terminal",
                div { class: "sk-form",
                    SkField { label: "Shell",
                        SaveInput { key: "{shell}", label: "Shell", placeholder: "System default", value: shell.clone(), disabled: blocked,
                            on_save: move |next: String| {
                                let command = with_program(shell_was.as_ref(), next);
                                if command.as_ref().is_some_and(|c| !c.valid()) { notices.show("That shell can't be used."); return; }
                                edit(Box::new(move |v| v.shell = command));
                            } }
                    }
                    SkField { label: "Arguments",
                        SaveInput { key: "{shell_args}", label: "Shell arguments", placeholder: "-l", value: shell_args.clone(), disabled: blocked || no_shell,
                            on_save: move |next: String| {
                                let args = to_args(&next);
                                if args.len() > 32 { notices.show("Use at most 32 arguments."); return; }
                                edit(Box::new(move |v| if let Some(c) = v.shell.as_mut() { c.arguments = args; }));
                            } }
                    }
                }
            }
            SkSection { title: "Language servers",
                SkCard {
                    for (index, row) in value.value.language_servers.iter().enumerate() {
                        SkRow { key: "{row.language}", title: language_name(&row.language), icon: "code",
                            meta: row.server_id.clone().unwrap_or_else(|| "Off".to_owned()),
                            onclick: move |_| if !blocked { language.set(Some(index)) } }
                    }
                    if value.value.language_servers.is_empty() { p { class: "sk-empty-line", "Using the defaults" } }
                    FoundServers { servers, draft, current, on_setup }
                    SkAddRow { label: "Add language", disabled: blocked || count >= 32, on_click: move |_| language.set(Some(count)) }
                }
            }
            SkSection { title: "Agent",
                SkCard {
                    SkRow { title: "Code tools for the agent", icon: "code",
                        end: rsx! { SkSwitch { label: "Code tools for the agent", value: saved.code_tools, disabled: blocked,
                            on_change: move |on: bool| edit(Box::new(move |v| v.code_tools = on)) } }
                    }
                    SkRow { title: "Format files after agent edits", icon: "file",
                        end: rsx! { SkSwitch { label: "Format files after agent edits", value: saved.format_after_edits, disabled: blocked,
                            on_change: move |on: bool| edit(Box::new(move |v| v.format_after_edits = on)) } }
                    }
                }
            }
        }
    }
}

/// A one-line text field that saves when typing ends (blur or Enter).
/// Keyed by its saved value, so a save elsewhere resets it.
#[component]
fn SaveInput(
    label: String,
    placeholder: String,
    value: String,
    #[props(default)] disabled: bool,
    on_save: EventHandler<String>,
) -> Element {
    let mut text = use_signal(|| value.clone());
    let commit = use_callback(move |_: ()| {
        let next = text.peek().trim().to_owned();
        if next != value.trim() {
            on_save.call(next);
        }
    });
    rsx! {
        Input { class: "sk-input mono", aria_label: label, placeholder, disabled, value: text(),
            oninput: move |event: FormEvent| text.set(event.value()),
            onblur: move |_| commit.call(()),
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Enter { commit.call(()) } }
    }
}

/// The Language menu: the known languages, with one not on the list first
/// when the row already names it. Adding leaves out languages already added.
pub(super) fn language_options(
    rows: &[LanguageServerChoice],
    index: usize,
    chosen: &str,
) -> Vec<DropdownOption> {
    let adding = index >= rows.len();
    let own =
        (!chosen.is_empty() && !LANGUAGES.iter().any(|(id, _, _)| *id == chosen)).then(|| {
            DropdownOption {
                value: chosen.to_owned(),
                label: chosen.to_owned(),
            }
        });
    own.into_iter()
        .chain(
            LANGUAGES
                .iter()
                .filter(|(id, _, _)| {
                    !adding
                        || !rows
                            .iter()
                            .any(|row| same_application_language(&row.language, id))
                })
                .map(|(id, name, _)| DropdownOption {
                    value: (*id).to_owned(),
                    label: (*name).to_owned(),
                }),
        )
        .collect()
}

/// The rows with `row` put at `index` (added past the end), or what is wrong with it.
pub(super) fn place_language(
    rows: &[LanguageServerChoice],
    index: usize,
    row: &LanguageServerChoice,
) -> Result<Vec<LanguageServerChoice>, &'static str> {
    let mut next = row.clone();
    next.language = next.language.trim().to_owned();
    next.server_id = next
        .server_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if next.language.is_empty() {
        return Err("Choose a language.");
    }
    if rows
        .iter()
        .enumerate()
        .any(|(at, r)| at != index && same_application_language(&r.language, &next.language))
    {
        return Err("That language is already set up.");
    }
    let mut rows = rows.to_vec();
    if index < rows.len() {
        rows[index] = next;
    } else {
        rows.push(next);
    }
    Ok(rows)
}

/// One language's server. A saved language saves each change at once; a new
/// one is added from the footer.
#[component]
fn LanguagePage(
    index: usize,
    blocked: bool,
    rows: Vec<LanguageServerChoice>,
    saved: bool,
    on_close: EventHandler<()>,
    on_save: EventHandler<(Vec<LanguageServerChoice>, bool)>,
) -> Element {
    let existing = rows.get(index).cloned();
    let adding = existing.is_none();
    let mut row = use_signal(|| {
        existing.clone().unwrap_or(LanguageServerChoice {
            language: String::new(),
            server_id: None,
            formatting: true,
            diagnostics: true,
        })
    });
    let mut error = use_signal(String::new);
    let current = row();
    let problem = place_language(&rows, index, &current).err().unwrap_or("");
    let options = language_options(&rows, index, &current.language);
    let commit = {
        let rows = rows.clone();
        use_callback(
            move |close: bool| match place_language(&rows, index, &row.peek()) {
                Ok(next) => {
                    error.set(String::new());
                    on_save.call((next, close));
                }
                Err(message) => error.set(message.to_owned()),
            },
        )
    };
    // A saved language: every change saves.
    let mut change = move |apply: Box<dyn FnOnce(&mut LanguageServerChoice)>| {
        row.with_mut(|r| apply(r));
        if !adding && !blocked {
            commit.call(false);
        }
    };
    let title = existing
        .as_ref()
        .map(|r| language_name(&r.language))
        .unwrap_or_else(|| "New language".to_owned());
    let menu = if adding {
        Vec::new()
    } else {
        let name = title.clone();
        let rows = rows.clone();
        vec![DetailAction::new(
            format!("Delete {name}"),
            EventHandler::new(move |_| {
                let mut next = rows.clone();
                next.remove(index);
                on_save.call((next, true));
            }),
        )
        .icon("trash")
        .danger(
            format!("Delete {name}?"),
            "Kanto falls back to its default for it.",
            "Delete",
        )]
    };
    let alert = if !error().is_empty() {
        error()
    } else if !adding {
        problem.to_owned()
    } else {
        String::new()
    };
    rsx! {
        DetailPage { title, saved, menu,
            lead: rsx! { span { class: "sk-hero-icon", SkIcon { name: "code", size: 20 } } },
            on_close: move |_| on_close.call(()),
            footer: adding.then(|| rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn", onclick: move |_| on_close.call(()), "Cancel" }
                Button { r#type: "button", class: "sk-btn primary", disabled: blocked, onclick: move |_| commit.call(true), "Add language" }
            }),
            section { aria_label: "Server",
                Div { class: "sk-section-head", h2 { "Server" } }
                SkCard {
                    SkRow { title: "Language", icon: "code",
                        end: rsx! { div { class: "sk-control-narrow",
                            Dropdown { aria_label: "Language", searchable: true, placeholder: "Choose", value: current.language.clone(), options, disabled: blocked,
                                on_change: move |picked: String| {
                                    let was = usual_server(&row.peek().language);
                                    change(Box::new(move |r| {
                                        let keep = r.server_id.as_deref().is_some_and(|s| !s.is_empty() && Some(s) != was);
                                        if adding && !keep { r.server_id = usual_server(&picked).map(str::to_owned); }
                                        r.language = picked;
                                    }));
                                } }
                        } }
                    }
                    SkRow { title: "Formatting", icon: "file",
                        end: rsx! { SkSwitch { label: "Formatting", value: current.formatting, disabled: blocked,
                            on_change: move |on: bool| change(Box::new(move |r| r.formatting = on)) } }
                    }
                    SkRow { title: "Diagnostics", icon: "error",
                        end: rsx! { SkSwitch { label: "Diagnostics", value: current.diagnostics, disabled: blocked,
                            on_change: move |on: bool| change(Box::new(move |r| r.diagnostics = on)) } }
                    }
                }
                div { class: "sk-form",
                    SkField { label: "Server", hint: "Off if empty",
                        Input { class: "sk-input mono", placeholder: "rust-analyzer", disabled: blocked, value: current.server_id.clone().unwrap_or_default(),
                            oninput: move |e: FormEvent| row.write().server_id = Some(e.value()),
                            onblur: move |_| if !adding && !blocked { commit.call(false) } }
                    }
                }
            }
            if !alert.is_empty() { p { class: "sk-alert", role: "alert", "{alert}" } }
        }
    }
}

#[component]
fn FoundServers(
    servers: Servers,
    draft: Signal<Option<Draft>>,
    current: bool,
    on_setup: Callback<KnownLspServer>,
) -> Element {
    let Some(draft) = draft() else {
        return rsx! {};
    };
    let waiting = (servers.found)().unwrap_or_default();
    rsx! {
        for (server, registration) in waiting.into_iter().map(|server| {
            let registration = servers.registration(&server);
            (server, registration)
        }) {
            if (registration == Registration::Compatible && !saved_server(&draft, &server))
                || (registration == Registration::Missing && server.path.is_some())
            {
                SkRow { key: "found-{server.id}", title: server.id.clone(),
                    meta: if registration == Registration::Compatible {
                        "Registered".to_owned()
                    } else {
                        format!("Found for {}", language_name(&server.language_id))
                    },
                    end: rsx! {
                        Button { r#type: "button", class: "sk-btn", disabled: !current || setup_request(&draft, &server).is_none(),
                            onclick: { let server = server.clone(); move |_| on_setup.call(server.clone()) },
                            if registration == Registration::Compatible { "Enable" } else { "Set up" } }
                    } }
            }
        }
        ServerDiscoveryError { servers }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(configuration: Configuration) -> String {
        fn scene(configuration: Configuration) -> Element {
            let draft = use_signal(|| Some(Draft::new(configuration.clone())));
            let servers = Servers {
                found: use_signal(|| None),
                registered: use_signal(Default::default),
                error: use_signal(|| None),
                retry: use_signal(|| ()),
            };
            let on_setup = use_callback(|_: KnownLspServer| {});
            let on_save = use_callback(|_: Option<bool>| {});
            rsx! { EditorPage { draft, current: true, servers, on_setup, on_save, actions: rsx! {}, show_actions: false } }
        }
        let mut dom = VirtualDom::new_with_props(scene, configuration);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn editor_settings_page_shows_editor_terminal_and_language_rows() {
        let mut configuration = Configuration {
            revision: 1,
            ..Default::default()
        };
        configuration.preferences.editor.language_servers = vec![
            LanguageServerChoice {
                language: "rust".into(),
                server_id: Some("rust-analyzer".into()),
                formatting: true,
                diagnostics: true,
            },
            LanguageServerChoice {
                language: "python".into(),
                server_id: None,
                formatting: true,
                diagnostics: true,
            },
        ];
        let html = page(configuration);
        for text in [
            "Editor",
            "Built-in",
            "Vim keys",
            "Terminal",
            "Shell",
            "System default",
            "Language servers",
            "Add language",
            "Rust",
            "rust-analyzer",
            "Python",
            "Code tools for the agent",
            "Format files after agent edits",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert_eq!(html.matches(">Off<").count(), 1, "{html}");
        assert!(!html.contains("<select") && !html.contains("Using the defaults"));
        assert!(!html.contains(">Command<"));
    }

    #[test]
    fn editor_settings_custom_editor_shows_program_and_arguments() {
        let mut configuration = Configuration::default();
        configuration.preferences.editor.external_editor = Some(EditorCommand {
            executable: "nvim-qt".into(),
            arguments: vec!["--nofork".into()],
        });
        let html = page(configuration);
        assert!(html.contains("Program") && html.contains("nvim-qt") && html.contains("--nofork"));
        assert!(html.contains("Using the defaults"));
    }

    #[test]
    fn editor_settings_menus_name_known_editors_and_languages() {
        let code = EditorCommand {
            executable: "code".into(),
            arguments: vec!["--wait".into()],
        };
        assert_eq!(editor_kind(None), "builtin");
        assert_eq!(editor_kind(Some(&code)), "code");
        assert_eq!(
            editor_kind(Some(&EditorCommand {
                arguments: vec!["--new-window".into()],
                ..code
            })),
            "custom"
        );
        let mut rows = vec![LanguageServerChoice {
            language: "rust".into(),
            server_id: None,
            formatting: true,
            diagnostics: true,
        }];
        let adding = language_options(&rows, 1, "");
        assert!(!adding.iter().any(|o| o.value == "rust"));
        rows[0].language = "Rust".into();
        let adding = language_options(&rows, 1, "");
        assert!(!adding.iter().any(|o| o.value == "rust"));
        assert!(adding.iter().any(|o| o.value == "cpp" && o.label == "C++"));
        let editing = language_options(&rows, 0, "rust");
        assert!(editing.iter().any(|o| o.value == "rust"));
        let own = language_options(&rows, 0, "nix");
        assert_eq!(own[0].value, "nix");
        assert_eq!(language_name("nix"), "nix");
        assert_eq!(language_name("csharp"), "C#");
        let row = |language: &str| LanguageServerChoice {
            language: language.into(),
            server_id: Some("  ".into()),
            formatting: true,
            diagnostics: true,
        };
        assert_eq!(
            place_language(&rows, 1, &row(" ")),
            Err("Choose a language.")
        );
        assert_eq!(
            place_language(&rows, 1, &row("rust")),
            Err("That language is already set up.")
        );
        let added = place_language(&rows, 1, &row(" go ")).unwrap();
        assert_eq!(
            (added[1].language.as_str(), added[1].server_id.clone()),
            ("go", None)
        );
        assert_eq!(place_language(&rows, 0, &row("rust")).unwrap().len(), 1);
        assert_eq!(to_args(" --wait  -n "), vec!["--wait", "-n"]);
    }
}
