//! Wide Extensions section: installed extensions as rows ending in "Add
//! extension", and a dialog per extension with its tools and versions.
use super::*;
use crate::features::mcp_settings::tool_label;
use crate::features::settings::kit::{
    MenuButton, MenuItem, MoreMenu, SkCard, SkRow, SkSection, SkSwitch,
};
use crate::features::settings_controls::SettingsModal;

pub(super) const MORE_BUTTON_ID: &str = "extension-config-more";

pub(super) struct Page {
    pub app: Signal<AppState>,
    pub active: bool,
    pub items: Signal<Option<ExtensionPage>>,
    pub search: Signal<String>,
    pub package: Signal<Option<PackageDraft>>,
    pub editor_open: Signal<bool>,
    pub config: Signal<Option<ConfigDraft>>,
    pub error: Signal<Option<String>>,
    pub pending: Signal<bool>,
    pub refresh: Signal<u64>,
    pub flight: Signal<Edit>,
    pub loads: Signal<Edit>,
    pub removal: Signal<Option<(run_view::Source, Removal)>>,
    pub blocked: bool,
    pub retained: bool,
    pub stale: bool,
    pub begin: EventHandler<bool>,
    pub save_package: EventHandler<()>,
    pub save_config: EventHandler<()>,
    pub start_update: EventHandler<ExtensionView>,
    pub load_versions: EventHandler<()>,
    pub removal_dialog: Element,
}

/// The row's second line: how many tools are on, then the version
/// ("Version 1" on the phone, as the mock).
pub(super) fn row_meta(view: &ExtensionView, compact: bool) -> String {
    let what = if view.kind == ExtensionKind::Instructions {
        "Instructions".to_owned()
    } else {
        format!(
            "{} of {} tools on",
            view.allowed_tools.len(),
            view.available_tools.len()
        )
    };
    if compact {
        format!("{what} · Version {}", view.version)
    } else {
        format!("{what} · {}", view.version)
    }
}

pub(super) fn page(page: Page) -> Element {
    let Page {
        app,
        active,
        items,
        mut search,
        package,
        mut editor_open,
        mut config,
        mut error,
        mut pending,
        mut refresh,
        mut flight,
        mut loads,
        mut removal,
        blocked,
        retained,
        stale,
        begin,
        save_package,
        save_config,
        start_update,
        load_versions,
        removal_dialog,
    } = page;
    let busy = pending();
    let query = search().to_lowercase();
    let listed = items();
    let open_package = editor_open().then(|| package()).flatten();
    let open_config = (editor_open() && open_package.is_none())
        .then(|| config())
        .flatten();
    let mut package = package;
    let discard = EventHandler::new(move |()| {
        flight.set(Default::default());
        loads.set(Default::default());
        pending.set(false);
        package.set(None);
        config.set(None);
        removal.set(None);
        editor_open.set(false);
        error.set(None);
        refresh += 1;
    });
    let locked = move || *pending.peek() && !stale;
    let dismiss_package = move |()| {
        if *pending.peek()
            || package
                .peek()
                .as_ref()
                .is_some_and(|d| d.activity.composing)
        {
            return;
        }
        if package
            .peek()
            .as_ref()
            .is_some_and(|d| d.from_file && d.expected.is_none() && d.file.is_none())
        {
            package.set(None);
            error.set(None);
        }
        editor_open.set(false);
    };
    let dismiss_config = move |()| {
        if *pending.peek() || config.peek().as_ref().is_some_and(|d| d.activity.composing) {
            return;
        }
        if config.peek().as_ref().is_some_and(ConfigDraft::dirty) {
            editor_open.set(false);
        } else {
            discard.call(());
        }
    };
    rsx! {
        style { dangerous_inner_html: crate::features::permissions_settings::TOOLS_CSS }
        section { class: "sk-page", inert: (!active).then_some(""),
            SkSection { title: "Extensions",
                if stale {
                    div { class: "sk-toolbar",
                        p { role: "alert", class: "sk-alert", "The machine changed. Discard your edits to continue." }
                        Button { r#type: "button", class: "sk-btn", onclick: move |_| discard.call(()), "Reload" }
                    }
                } else if let Some(message) = error().filter(|_| open_package.is_none() && open_config.is_none()) {
                    div { class: "sk-toolbar",
                        p { role: "alert", class: "sk-alert", "{message}" }
                        Button { r#type: "button", class: "sk-btn", disabled: busy, onclick: move |_| refresh += 1, "Retry" }
                    }
                }
                if retained && !editor_open() && !stale {
                    Button { r#type: "button", class: "sk-btn", onclick: move |_| editor_open.set(true), "Continue editing" }
                }
                if let Some(listed) = listed {
                    if listed.items.len() > 4 || !query.is_empty() {
                        Input { class: "sk-input sk-list-search", r#type: "search", aria_label: "Search installed extensions", placeholder: "Search extensions",
                            value: search(), oninput: move |e: FormEvent| search.set(e.value()) }
                    }
                    SkCard {
                        for v in listed.items.iter().filter(|v| format!("{} {} {}", v.name, v.reference.id, v.version).to_lowercase().contains(&query)).cloned() {
                            SkRow { key: "{v.reference.id}", title: v.name.clone(), icon: "puzzle", meta: row_meta(&v, false),
                                onclick: (!blocked && !retained).then(|| { let v = v.clone(); EventHandler::new(move |()| {
                                    editor_open.set(true);
                                    config.set(Some(ConfigDraft { source: run_view::capture(app), activity: Default::default(), enabled: v.enabled, grants: v.allowed_tools.clone(), instructions: v.instructions_granted, versions_more: v.versions.len() == 32, view: v.clone() }));
                                }) }),
                                end: rsx! { if !v.enabled { span { class: "sk-chip", "Off" } } },
                            }
                        }
                        if listed.items.is_empty() { p { class: "sk-empty-line", "No extensions yet" } }
                        MenuButton { label: "Add extension", row: true, disabled: blocked || retained, pick_moves_focus: true,
                            items: vec![MenuItem::new("bundle", "Instruction bundle").icon("file"), MenuItem::new("file", "Extension file").icon("download")],
                            on_pick: move |value: String| begin.call(value == "file") }
                    }
                    if let Some(after) = listed.next_after {
                        Button { r#type: "button", class: "sk-btn ghost sk-more", disabled: busy,
                            onclick: move |_| {
                                let source = run_view::capture(app);
                                let after = after.clone();
                                let generation = loads.peek().clone();
                                let mut items = items;
                                spawn(async move {
                                    let r = match endpoint(&source) { Ok(e) => e.list_extensions(Some(after)).await, Err(e) => Err(e) };
                                    if !source.runtime_current() || *loads.peek() != generation { return; }
                                    match r {
                                        Ok(next) => items.with_mut(|p| if let Some(p) = p {
                                            for row in next.items { if !p.items.iter().any(|v| v.reference.id == row.reference.id) { p.items.push(row) } }
                                            p.next_after = next.next_after
                                        }),
                                        Err(e) => crate::features::notice::show(app, e.to_string()),

                                    }
                                });
                            },
                            "Show more"
                        }
                    }
                } else if error().is_none() {
                    crate::components::shared::loading::Loading { label: "Loading installed extensions" }
                }
            }
        }
        if let Some(d) = open_package {
            SettingsModal {
                title: if d.expected.is_some() { "Update extension" } else if d.from_file { "Extension from file" } else { "Add extension" },
                large: true, open: true, on_close: dismiss_package,
                close_disabled: busy || d.activity.composing,
                footer: rsx! {
                    span { class: "settings-modal-grow" }
                    Button { r#type: "button", class: "sk-btn", disabled: (busy && !stale) || d.activity.composing,
                        onclick: move |_| if !locked() && !package.peek().as_ref().is_some_and(|d| d.activity.composing) { discard.call(()) }, "Discard" }
                    Button { r#type: "button", class: "sk-btn primary", disabled: blocked || d.activity.composing || (d.from_file && d.file.is_none()),
                        onclick: move |_| save_package.call(()), if d.expected.is_some() { "Save" } else { "Add" } }
                },
                div { class: "sk-form",
                    oncompositionstart: move |_| package.with_mut(|d| if let Some(d) = d { d.activity.composition(true) }),
                    oncompositionend: move |_| package.with_mut(|d| if let Some(d) = d { d.activity.composition(false) }),
                    if d.from_file {
                        ExtensionFileInput { package, disabled: blocked, desktop: true }
                    } else {
                        div { class: "sk-grid",
                            label { class: "sk-field", span { "Name" }
                                Input { class: "sk-input", value: d.name.clone(), disabled: blocked,
                                    oninput: move |e: FormEvent| package.with_mut(|d| if let Some(d) = d { d.name = e.value(); d.activity.edited() }) }
                            }
                            label { class: "sk-field", span { "Version" }
                                Input { class: "sk-input", value: d.version.clone(), disabled: blocked,
                                    oninput: move |e: FormEvent| package.with_mut(|d| if let Some(d) = d { d.version = e.value(); d.activity.edited() }) }
                            }
                        }
                        label { class: "sk-field", span { "Instructions" }
                            Textarea { class: "sk-input", rows: "9", value: d.text.clone(), disabled: blocked || d.text.contains('\r'),
                                oninput: move |e: FormEvent| package.with_mut(|d| if let Some(d) = d { d.text = e.value(); d.activity.edited() }) }
                        }
                        if d.text.contains('\r') {
                            Button { r#type: "button", class: "sk-btn", disabled: blocked,
                                onclick: move |_| package.with_mut(|d| if let Some(d) = d {
                                    d.text = d.text.replace("\r\n", "\n").replace('\r', "\n");
                                    d.activity.edited();
                                }), "Convert line endings to edit" }
                        }
                    }
                }
            }
        }
        if let Some(d) = open_config {
            {config_modal(app, d, config, removal, error, blocked, busy, stale, EventHandler::new(dismiss_config), discard, pending, save_config, start_update, load_versions)}
        }
        {removal_dialog}
    }
}

/// One extension: On in the header with Update and Uninstall behind "⋯", its
/// tools to allow, and earlier installs to restore.
#[allow(clippy::too_many_arguments)]
fn config_modal(
    app: Signal<AppState>,
    d: ConfigDraft,
    mut config: Signal<Option<ConfigDraft>>,
    mut removal: Signal<Option<(run_view::Source, Removal)>>,
    error: Signal<Option<String>>,
    blocked: bool,
    busy: bool,
    stale: bool,
    on_close: EventHandler<()>,
    discard: EventHandler<()>,
    pending: Signal<bool>,
    save_config: EventHandler<()>,
    start_update: EventHandler<ExtensionView>,
    load_versions: EventHandler<()>,
) -> Element {
    let dirty = d.dirty();
    let instructions = d.view.kind == ExtensionKind::Instructions;
    let view = d.view.clone();
    let reference = d.view.reference.clone();
    let mut menu = vec![MenuItem::new("update", "Update")];
    menu.push(MenuItem::new("uninstall", "Uninstall").danger());
    rsx! {
        SettingsModal { title: d.view.name.clone(), open: true, on_close, close_disabled: busy,
            head_end: rsx! {
                span { class: "ext-version", "{d.view.version}" }
                SkSwitch { label: "On", value: d.enabled, disabled: blocked,
                    on_change: move |on: bool| config.with_mut(|d| if let Some(d) = d {
                        d.enabled = on;
                        if d.view.kind == ExtensionKind::Instructions { d.instructions = on; }
                        d.activity.edited()
                    }) }
                MoreMenu { items: menu, disabled: blocked || dirty, pick_moves_focus: true, trigger_id: MORE_BUTTON_ID.to_owned(),
                    on_pick: move |value: String| if value == "update" {
                        start_update.call(view.clone())
                    } else {
                        removal.set(Some((run_view::capture(app), Removal::Uninstall(reference.clone()))))
                    } }
            },
            footer: rsx! {
                span { class: "settings-modal-grow" }
                Button { r#type: "button", class: "sk-btn", disabled: busy && !stale,
                    onclick: move |_| if !*pending.peek() || stale { discard.call(()) },
                    if dirty { "Discard" } else { "Cancel" } }
                Button { r#type: "button", class: "sk-btn primary", disabled: blocked || !dirty || d.activity.composing, onclick: move |_| save_config.call(()), "Save" }
            },
            div { class: "sk-form",
                if instructions {
                    InstructionsText { app, reference: d.view.reference.clone() }
                }
                if !d.view.available_tools.is_empty() {
                    SkCard {
                        for tool in d.view.available_tools.clone() {
                            SkRow { key: "{tool}", title: tool_label(&tool), icon: "wrench",
                                end: rsx! {
                                    SkSwitch { label: format!("Allow {}", tool_label(&tool)), value: d.grants.contains(&tool), disabled: blocked,
                                        on_change: { let tool = tool.clone(); move |on: bool| config.with_mut(|d| if let Some(d) = d {
                                            d.grants.retain(|v| v != &tool);
                                            if on { d.grants.push(tool.clone()) }
                                            d.activity.edited()
                                        }) } }
                                } }
                        }
                    }
                }
                if !d.view.versions.is_empty() {
                    div { class: "sk-section-head", h2 { "Versions" } }
                    SkCard {
                        SkRow { title: d.view.version.clone(), meta: format!("Install {}", d.view.reference.revision),
                            end: rsx! { span { class: "sk-note", "Current" } } }
                        for revision in d.view.versions.iter().copied().filter(|r| *r != d.view.reference.revision) {
                            SkRow { key: "{revision}", title: format!("Install {revision}"),
                                end: rsx! {
                                    Button { r#type: "button", class: "sk-btn", disabled: blocked || dirty,
                                        onclick: { let r = d.view.reference.clone(); move |_| removal.set(Some((run_view::capture(app), Removal::Rollback(r.clone(), revision)))) },
                                        "Restore" }
                                } }
                        }
                    }
                    if d.versions_more {
                        Button { r#type: "button", class: "sk-btn ghost", disabled: blocked, onclick: move |_| load_versions.call(()), "Load older versions" }
                    }
                }
            }
        }
    }
}

/// The saved instruction text, read when the dialog opens.
#[component]
fn InstructionsText(app: Signal<AppState>, reference: ExtensionRef) -> Element {
    let text = use_resource(use_reactive!(|reference| async move {
        let source = run_view::capture(app);
        match endpoint(&source) {
            Ok(e) => e.inspect_extension_instructions(reference).await,
            Err(e) => Err(e),
        }
    }));
    let body = match text() {
        None => return rsx! {},
        Some(Ok(text)) if text.trim().is_empty() => "No instructions".to_owned(),
        Some(Ok(text)) => text,
        Some(Err(_)) => {
            return rsx! { p { role: "alert", class: "sk-alert", "Couldn't load the instructions." } }
        }
    };
    rsx! { div { class: "sk-field", span { "Instructions" } pre { class: "sk-code ext-instructions", "{body}" } } }
}
